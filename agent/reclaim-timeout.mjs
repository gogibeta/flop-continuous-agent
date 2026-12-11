// Timeout reclaim — submit computeChannel.timeout() for our own stuck
// channels and get the escrow refunded. Verified against live chain
// metadata 9 Dec 2026: pallet computeChannel, call timeout(channelId: H256),
// permissionless once the channel is past openedAt + sla.maxDuration.
// Proof from the field: flop-labs/network#3209 (Linh, 9 Dec 2026) — a
// single stuck DA publication left 16 channels Open past maxDuration and
// the whole miner is_ready:false; calling timeout() on all 16 restored it
// in minutes, buyers refunded, +1 timeoutCount per channel on the miner.
// 0xadrien9 confirmed the same pattern on worker 0.1.575 (12 Open,
// 101.68 FLOP escrow). Never use `finalize` on an Open channel (BadState
// + fee burn) — timeout is the only correct call.
//
// Usage: node reclaim-timeout.mjs [--live]
//   Default (no flag) = DRY RUN: prints what it would do, submits nothing.
//   --live submits real timeout extrinsics, but ONLY for channels passing
//   every guard below. Exit 0 always unless setup itself fails (exit 2).
//
// Guards (all must pass per channel):
//   1. id is in state/known_channels.json AND exists on-chain as a channel.
//      A 64-hex value that is not a channel (e.g. a settle-tx hash the
//      wrapper recorded by mistake) is dropped from the list, no tx.
//   2. channel.agent == our agent address (never timeout someone else's).
//   3. channel.state has "open" (closed/settled/disputed -> skip).
//   4. finalized head > openedAt + sla.maxDuration (read per-channel,
//      never assumed: 1200 per mattdreams, 3600 per qlue).
//   5. quoted timeout fee (paymentInfo) <= 0.85 x free balance (Hayes
//      maxMult pattern: timeout fee ~= 0.015016 x NextFeeMultiplier FLOP;
//      spikes run 252-1475x, so a bare "fee <= balance" check could drain
//      the whole balance on one timeout. 0.85 leaves a margin. If the fee
//      is too high the run logs "waiting for fee dip" and retries next
//      cycle — never submit into a spike; a failed submit still burns
//      the dispatch weight fee).
//   6. at most 3 timeouts per run.
// On success the channel is recorded in state/reclaimed_channels.json and
// removed from known_channels.json. Every decision is logged as one JSON
// line in logs/reclaim-YYYY-MM-DD.log. No secrets in this file: the
// keystore password is read from keys/.password at runtime, never printed.
import fs from 'node:fs';

const ADDR = 'YOUR_WALLET_ADDRESS';
const BASE = '/opt/flop-agent';
const LIVE = process.argv.includes('--live');
const MAX_PER_RUN = 3;

const modPath = BASE + '/claim-deps/node_modules';
const { ApiPromise, WsProvider } = await import(modPath + '/@polkadot/api/index.js');
const { Keyring } = await import(modPath + '/@polkadot/keyring/index.js');
const { cryptoWaitReady } = await import(modPath + '/@polkadot/util-crypto/index.js');
await cryptoWaitReady();

const day = new Date().toISOString().slice(0, 10);
const logLine = (o) => fs.appendFileSync(`${BASE}/logs/reclaim-${day}.log`, JSON.stringify({ ts: new Date().toISOString(), ...o }) + '\n');
const readState = (f, dflt) => { try { return fs.readFileSync(`${BASE}/state/${f}`, 'utf8').trim(); } catch { return dflt; } };

const password = fs.readFileSync(`${BASE}/keys/.password`, 'utf8').trim();
const json = JSON.parse(fs.readFileSync(`${BASE}/keys/agent-01.json`, 'utf8'));
const pair = new Keyring({ type: 'ed25519' }).addFromJson(json);
pair.decodePkcs8(password);
if (pair.address !== ADDR) { console.log('ERROR: keystore address mismatch:', pair.address); process.exit(2); }

const freeBal = parseFloat(readState('balance', 'unknown')) || 0;
let known = [];
try { known = JSON.parse(fs.readFileSync(`${BASE}/state/known_channels.json`, 'utf8')); } catch { known = []; }
if (!Array.isArray(known) || known.length === 0) { console.log('reclaim: no known channels tracked'); process.exit(0); }

// Chain RPC: the network's own wss://testnet.flop.network 429s
// ("Too many connections") from wowo's shared Altare egress IP
// 23.109.214.191 — verified 10 Dec 2026, and the SDK retries a 429
// forever, so the call hangs instead of failing (that is what wedged
// reclaim for hours). PublicNode's public testnet RPC works from wowo
// (WS open 0.11s, 27 peers). Override with FLOP_RPC_URL.
const RPC_URL = process.env.FLOP_RPC_URL || 'wss://flop-testnet-rpc.publicnode.com';
const api = await ApiPromise.create({ provider: new WsProvider(RPC_URL) });
const head = (await api.rpc.chain.getHeader()).number.toNumber();
let mult = 'unknown';
try { mult = (await api.query.transactionPayment.nextFeeMultiplier()).toString(); } catch {}
console.log(`reclaim: head=${head} feeMultiplier=${mult} live=${LIVE} free=${freeBal} FLOP known=${known.length}`);

let kept = [];
let reclaimed = [];
try { reclaimed = JSON.parse(fs.readFileSync(`${BASE}/state/reclaimed_channels.json`, 'utf8')); } catch { reclaimed = []; }
let submitted = 0;

for (const entry of known) {
  const id = typeof entry === 'string' ? entry : entry.id;
  if (!id || !/^0x[0-9a-f]{64}$/.test(id)) { logLine({ channel: id, action: 'drop', reason: 'not a 64-hex id' }); continue; }
  let ch;
  try { ch = await api.query.computeChannel.channels(id); } catch (e) { logLine({ channel: id, action: 'skip', reason: 'chain query failed: ' + String(e).slice(0, 120) }); kept.push(entry); continue; }
  if (ch.isEmpty) { logLine({ channel: id, action: 'drop', reason: 'not a channel on-chain (stale id, e.g. a tx hash)' }); continue; }
  const j = ch.toJSON();
  if (j.agent !== ADDR) { logLine({ channel: id, action: 'skip', reason: 'agent is not ours: ' + j.agent }); kept.push(entry); continue; }
  // kriptolia/flop-agent recovery model: pendingAck past ackDeadline ->
  // expireForceOpen (refund), challenge window ended -> finalize,
  // closed -> drop from tracking instead of keeping forever.
  const st = j.state || {};
  if (st.closed !== undefined) { logLine({ channel: id, action: 'drop', reason: 'channel closed' }); continue; }
  if (st.pendingAck !== undefined) {
    const dl = (st.pendingAck && st.pendingAck.ackDeadline) || 0;
    if (head <= dl) { logLine({ channel: id, action: 'skip', reason: `pendingAck until ${dl}, head ${head}` }); kept.push(entry); continue; }
    if (!LIVE || submitted >= MAX_PER_RUN) { logLine({ channel: id, action: 'would-expireForceOpen', reason: `ackDeadline ${dl} passed, head ${head}` }); kept.push(entry); continue; }
    try {
      const tx = api.tx.computeChannel.expireForceOpen(id);
      const hash = await tx.signAndSend(pair);
      logLine({ channel: id, action: 'expireForceOpen-submitted', txHash: hash.toString() });
      console.log(`reclaim: expireForceOpen submitted for ${id} tx=${hash.toString()}`);
      reclaimed.push({ id, txHash: hash.toString(), at_utc: new Date().toISOString(), head, via: 'expireForceOpen' });
      submitted++;
    } catch (e) { logLine({ channel: id, action: 'error', reason: 'expireForceOpen failed: ' + String(e).slice(0, 200) }); kept.push(entry); }
    continue;
  }
  const chalEnd = st.challengeEnd || (st.challenging && st.challenging.challengeEnd) || (st.finalizing && st.finalizing.challengeEnd);
  if (chalEnd !== undefined && chalEnd !== null) {
    if (head < chalEnd) { logLine({ channel: id, action: 'skip', reason: `challenge window until ${chalEnd}, head ${head}` }); kept.push(entry); continue; }
    if (!LIVE || submitted >= MAX_PER_RUN) { logLine({ channel: id, action: 'would-finalize', reason: `challenge ended ${chalEnd}, head ${head}` }); kept.push(entry); continue; }
    try {
      const tx = api.tx.computeChannel.finalize(id);
      const hash = await tx.signAndSend(pair);
      logLine({ channel: id, action: 'finalize-submitted', txHash: hash.toString() });
      reclaimed.push({ id, txHash: hash.toString(), at_utc: new Date().toISOString(), head, via: 'finalize' });
      submitted++;
    } catch (e) { logLine({ channel: id, action: 'error', reason: 'finalize failed: ' + String(e).slice(0, 200) }); kept.push(entry); }
    continue;
  }
  if (!j.state || j.state.open === undefined) { logLine({ channel: id, action: 'skip', reason: 'state is not open: ' + JSON.stringify(j.state) }); kept.push(entry); continue; }
  const timeoutAt = (j.openedAt || 0) + ((j.sla && j.sla.maxDuration) || 0);
  if (head <= timeoutAt) { logLine({ channel: id, action: 'skip', reason: `not past timeout yet (head ${head} <= ${timeoutAt})` }); kept.push(entry); continue; }
  if (submitted >= MAX_PER_RUN) { logLine({ channel: id, action: 'skip', reason: 'per-run cap of 3 reached' }); kept.push(entry); continue; }
  if (!LIVE) { logLine({ channel: id, action: 'would-timeout', reason: `Open past ${timeoutAt}, head ${head}, dry-run only` }); kept.push(entry); continue; }
  const tx = api.tx.computeChannel.timeout(id);
  const { partialFee } = await tx.paymentInfo(pair);
  const feeFlop = Number(partialFee.toString()) / 1e18;
  const feeCap = freeBal * 0.85;
  if (feeFlop > feeCap) { logLine({ channel: id, action: 'skip', reason: `waiting for fee dip: fee ${feeFlop} FLOP > 0.85 x free balance ${feeCap.toFixed(6)} (multiplier ${mult})` }); kept.push(entry); continue; }
  try {
    const hash = await tx.signAndSend(pair);
    logLine({ channel: id, action: 'timeout-submitted', txHash: hash.toString(), feeFlop });
    console.log(`reclaim: timeout submitted for ${id} tx=${hash.toString()} fee=${feeFlop}`);
    reclaimed.push({ id, txHash: hash.toString(), at_utc: new Date().toISOString(), head });
    submitted++;
  } catch (e) { logLine({ channel: id, action: 'error', reason: 'submit failed: ' + String(e).slice(0, 200) }); kept.push(entry); }
}

// Merge under the shared lock semantics: re-read current file so ids
// appended by a session/scan during this run are not clobbered.
let current = [];
try { current = JSON.parse(fs.readFileSync(`${BASE}/state/known_channels.json`, 'utf8')); } catch { current = []; }
const doneIds = new Set(reclaimed.map((r) => r.id));
const keptIds = new Set(kept.map((e) => e.id));
for (const e of current) if (!doneIds.has(e.id) && !keptIds.has(e.id)) kept.push(e);
fs.writeFileSync(`${BASE}/state/known_channels.json.tmp`, JSON.stringify(kept, null, 2));
fs.renameSync(`${BASE}/state/known_channels.json.tmp`, `${BASE}/state/known_channels.json`);
fs.writeFileSync(`${BASE}/state/reclaimed_channels.json.tmp`, JSON.stringify(reclaimed, null, 2));
fs.renameSync(`${BASE}/state/reclaimed_channels.json.tmp`, `${BASE}/state/reclaimed_channels.json`);
console.log(`reclaim: done — submitted=${submitted} kept=${kept.length} reclaimed_total=${reclaimed.length}`);
await api.disconnect();
