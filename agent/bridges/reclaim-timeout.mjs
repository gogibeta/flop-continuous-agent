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
//   5. quoted timeout fee (paymentInfo) within the relief budget:
//      when parked escrow is known, cumulative fees <=
//      min(0.99 x free, 0.5 x parked) — a wallet with 4.374 parked
//      and 0.16 free may pay a 0.15 fee to recover it (the old
//      0.85 x free cap deadlocked exactly that case), while fees
//      can never exceed half the recovered escrow. Unknown parked
//      keeps the base budget. Never submit into a spike.
//   6. at most 3 timeouts per run.
// On success the channel is recorded in state/reclaimed_channels.json and
// removed from known_channels.json. Every decision is logged as one JSON
// line in logs/reclaim-YYYY-MM-DD.log. No secrets in this file: the
// keystore password is read from keys/.password at runtime, never printed.
import fs from 'node:fs';
import { fileURLToPath } from 'node:url';
import path from 'node:path';

// BASE resolves from this script's own directory (not a hardcoded
// /opt/flop-agent). FLOP_BASE env still overrides. BUGFIX 12 Dec 2026
// (MISTAKES #51): the old hardcoded BASE meant agents 02-10 read
// agent-01's password (decode fails), agent-01's known_channels.json
// and logs. The keystore is found by globbing keys/agent-*.json
// (exactly one per agent dir) and the address is derived from it.
const BASE = process.env.FLOP_BASE || path.dirname(fileURLToPath(import.meta.url));
let ADDR = process.env.FLOP_ADDR || process.env.AGENT || '';
try { ADDR = fs.readFileSync(`${BASE}/keys/.identity`, 'utf8').trim().split(/\s+/)[0] || ADDR; } catch {}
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
const keystoreFiles = fs.readdirSync(`${BASE}/keys`).filter((f) => /^agent-.*\.json$/.test(f));
if (keystoreFiles.length !== 1) { console.log('ERROR: expected exactly one keys/agent-*.json, found', keystoreFiles.length); process.exit(2); }
const json = JSON.parse(fs.readFileSync(`${BASE}/keys/${keystoreFiles[0]}`, 'utf8'));
const pair = new Keyring({ type: 'ed25519' }).addFromJson(json);
pair.decodePkcs8(password);
// The keystore is the source of truth for the address: if the ADDR
// constant/env disagrees, trust the key (a stale per-agent sed must
// never make us timeout someone else's channel).
if (pair.address && pair.address !== ADDR) { console.log('ADDR from keystore:', pair.address); ADDR = pair.address; }
if (!pair.address) { console.log('ERROR: keystore address empty'); process.exit(2); }

let freeBal = null; // fresh chain read after connect; unknown refuses submit
let feesSpent = 0;
let recoveredEscrow = 0; // #123 partial-reclaim aggregate escrow submitted this run
let dispatchErrors = 0;
const submittedThisRun = [];
function atomicWrite(path, value) {
  const tmp = path + '.tmp.' + process.pid;
  fs.writeFileSync(tmp, JSON.stringify(value, null, 2));
  fs.renameSync(tmp, path);
}
let known = [];
try { known = JSON.parse(fs.readFileSync(`${BASE}/state/known_channels.json`, 'utf8')); } catch { known = []; }
// Per-channel deterministic dispatch-error ledger (shared shape
// with Rust reclaim_native): state/reclaim_dispatch_errors.json
// {id:{count,last_error_at(epoch secs),state,error}}. Cooldown
// 1h -> 6h -> 24h; after 3 errors in the same channel state,
// stop until the on-chain state changes.
let errorLedger = {};
try { errorLedger = JSON.parse(fs.readFileSync(`${BASE}/state/reclaim_dispatch_errors.json`, 'utf8')); } catch { errorLedger = {}; }
if (!errorLedger || typeof errorLedger !== 'object' || Array.isArray(errorLedger)) errorLedger = {};
const errorLedgerRemoved = new Set();
function persistErrorLedger() {
  if (!LIVE) return;
  let disk = {};
  try { disk = JSON.parse(fs.readFileSync(`${BASE}/state/reclaim_dispatch_errors.json`, 'utf8')); } catch { disk = {}; }
  if (!disk || typeof disk !== 'object' || Array.isArray(disk)) disk = {};
  for (const id of errorLedgerRemoved) delete disk[id];
  for (const [id, e] of Object.entries(errorLedger)) if (!errorLedgerRemoved.has(id)) disk[id] = e;
  atomicWrite(`${BASE}/state/reclaim_dispatch_errors.json`, disk);
}
function errorGate(id, stateLabel) {
  const e = errorLedger[id];
  if (!e || !e.count) return null;
  if (e.state && e.state !== stateLabel) return null; // state changed
  const cooldown = e.count >= 3 ? 24 * 3600 : e.count === 2 ? 6 * 3600 : 3600;
  const age = Math.floor(Date.now() / 1000) - (e.last_error_at || 0);
  if (age < cooldown) return `dispatch-error cooldown: ${e.count} deterministic error(s), ${cooldown - age}s left (state ${stateLabel})`;
  if (e.count >= 3) return `dispatch-error stop: ${e.count} deterministic errors in state ${stateLabel} — waiting for state change`;
  return null;
}
function recordDispatchError(id, stateLabel, error) {
  const prev = errorLedger[id];
  const count = prev && prev.state === stateLabel ? (prev.count || 0) + 1 : 1;
  errorLedger[id] = { count, last_error_at: Math.floor(Date.now() / 1000), state: stateLabel, error: String(error).slice(0, 200) };
  errorLedgerRemoved.delete(id);
  persistErrorLedger();
  return count;
}
function clearDispatchError(id) {
  if (errorLedger[id]) { delete errorLedger[id]; errorLedgerRemoved.add(id); persistErrorLedger(); }
}
if (!Array.isArray(known) || known.length === 0) { console.log('reclaim: no known channels tracked'); process.exit(0); }

// Chain RPC: the network's own wss://testnet.flop.network can 429
// ("Too many connections") from a shared egress IP, and the SDK
// retries a 429 forever, so the call hangs instead of failing.
// PublicNode's public testnet RPC is the default. Override FLOP_RPC_URL.
const RPC_URL = process.env.FLOP_RPC_URL || 'wss://flop-testnet-rpc.publicnode.com';
// RPC connect retry with backoff (17 Dec); genesis/runtime
// incompatibility fails fast — never submit on the wrong chain.
const EXPECTED_GENESIS = '0x0000000000000000000000000000000000000000000000000000000000000000';
let api = null;
for (let attempt = 0; attempt < 3 && !api; attempt++) {
  try {
    api = await Promise.race([
      ApiPromise.create({ provider: new WsProvider(RPC_URL) }),
      new Promise((_, rej) => setTimeout(() => rej(new Error('WS connect timeout 60s')), 60000)),
    ]);
  } catch (e) {
    const msg = String(e?.message || e);
    if (/genesis|runtime.*incompat|spec.?version/i.test(msg)) {
      console.log(`reclaim: RUNTIME_INCOMPATIBLE/GENESIS_MISMATCH ${msg} — no submit`);
      process.exit(2);
    }
    if (attempt === 2) { console.log(`reclaim: RPC connect failed after 3 attempts: ${msg}`); process.exit(2); }
    await new Promise((r) => setTimeout(r, [2000, 5000][attempt]));
  }
}
{
  const genesis = api.genesisHash?.toString()?.toLowerCase();
  if (genesis && genesis !== EXPECTED_GENESIS) {
    console.log(`reclaim: GENESIS_MISMATCH ${genesis} != expected — no submit`);
    await api.disconnect().catch(() => {});
    process.exit(2);
  }
  try { console.log(`reclaim: runtime spec=${api.runtimeVersion?.specVersion?.toString()}`); } catch {}
}
const head = (await api.rpc.chain.getHeader()).number.toNumber();
let multRaw = 'unknown'; let mult = 'unknown';
try {
  multRaw = (await api.query.transactionPayment.nextFeeMultiplier()).toString();
  mult = (Number(BigInt(multRaw)) / 1e18).toFixed(4);
} catch {}
try {
  const account = await api.query.system.account(ADDR);
  const freeRaw = account?.data?.free?.toString();
  if (freeRaw !== undefined) freeBal = Number(BigInt(freeRaw)) / 1e18;
} catch {}
console.log(`reclaim: head=${head} feeMultiplier=${mult}x raw=${multRaw} live=${LIVE} free=${freeBal ?? 'unknown'} FLOP known=${known.length}`);

let kept = [];
let reclaimed = [];
try { reclaimed = JSON.parse(fs.readFileSync(`${BASE}/state/reclaimed_channels.json`, 'utf8')); } catch { reclaimed = []; }
const reclaimedIds = new Set((Array.isArray(reclaimed) ? reclaimed : [])
  .filter((r) => typeof r === 'string' || r.status !== 'submitted_unknown')
  .map((r) => (typeof r === 'string' ? r : r.id)).filter(Boolean));
const submittedUnknown = new Map((Array.isArray(reclaimed) ? reclaimed : [])
  .filter((r) => typeof r === 'object' && r.status === 'submitted_unknown')
  .map((r) => [r.id, r]));
let submitted = 0;
// Fee guard (same 0.85 x free-balance cap as the timeout path, MISTAKES
// #51): quote paymentInfo before ANY submit and refuse into a spike.
// Returns the fee in FLOP, or null when the fee is too high to submit.
async function feeOk(tx, escrowFlop) {
  try {
    const { partialFee } = await tx.paymentInfo(pair);
    const feeFlop = Number(partialFee.toString()) / 1e18;
    if (!Number.isFinite(feeFlop) || feeFlop <= 0) return null;
    if (!LIVE) return feeFlop; // dry-run quotes only, submits nothing
    if (freeBal === null) return null;
    // Relief budget (17 Dec 2026, mirrors Rust
    // reclaim_native::budget_cap_parked): known parked escrow
    // -> cumulative fees <= min(0.99*free, 0.5*parked), so a
    // low-free wallet can pay to recover escrow >> fee (old
    // 0.85*free deadlocked it) but never >50% of recovered.
    // Unknown parked keeps the base budget.
    // Per-channel economics (19 Dec 2026 fix): fee <= 50% of
    // THIS channel's chain escrow (old aggregate denominator let
    // a 1.356 fee reclaim 1.15 escrow at 100x, net -0.206).
    // Partial reclaim (#123): cumulative fees <= 50% of escrow
    // recovered so far this run + this channel, and <= balance
    // cap. The old cumulative-vs-single-escrow rule blocked a
    // second channel that itself passed the per-channel cap
    // (0.4+0.4 fees vs 0.5 cap on 1.0 escrows). Passing channels
    // submit; failing channels skip. Unknown escrow fails closed.
    if (!Number.isFinite(escrowFlop) || escrowFlop <= 0) return null;
    if (feeFlop > escrowFlop * 0.5) return null;
    const multNum = Number(mult);
    const balanceCap = freeBal >= 3
      ? Math.min(freeBal * 0.85, Math.max(1.2, 0.015016 * (Number.isFinite(multNum) ? multNum : 0)))
      : freeBal * 0.99;
    const budget = Math.min(balanceCap, 0.5 * (recoveredEscrow + escrowFlop));
    if (feesSpent + feeFlop > budget) return null;
    return feeFlop;
  } catch { return null; }
}
// Wait for in-block/finalized or a dispatch error. Broadcast alone is
// not proof: recording it as reclaimed and dropping tracking stranded
// escrow when inclusion never happened.
async function submitAndWait(tx) {
  return await new Promise((resolve) => {
    let done = false; let unsub = null;
    const finish = (result) => {
      if (done) return; done = true;
      try { if (unsub) unsub(); } catch {}
      resolve(result);
    };
    const timer = setTimeout(() => finish({ status: 'submitted_unknown', hash: tx.hash.toString() }), 120000);
    tx.signAndSend(pair, (result) => {
      const hash = result.txHash?.toString() || tx.hash.toString();
      if (result.dispatchError) {
        clearTimeout(timer);
        finish({ status: 'dispatch_error', hash, error: result.dispatchError.toString() });
      } else if (result.status?.isInBlock || result.status?.isFinalized) {
        clearTimeout(timer);
        finish({ status: result.status.isFinalized ? 'finalized' : 'in_block', hash });
      } else if (result.status?.isInvalid || result.status?.isDropped || result.status?.isUsurped || result.status?.isRetracted) {
        clearTimeout(timer);
        finish({ status: 'dispatch_error', hash, error: result.status.type || 'invalid/dropped' });
      }
    }).then((u) => { unsub = u; }).catch((e) => {
      clearTimeout(timer);
      finish({ status: 'dispatch_error', hash: tx.hash.toString(), error: String(e).slice(0, 200) });
    });
  });
}
async function submitReclaim(tx, id, via, feeFlop, stateLabel, escrowFlop) {
  const result = await submitAndWait(tx);
  if (result.status === 'dispatch_error') {
    // A dispatch error still burns the weight fee on-chain, so it
    // counts against the cumulative budget and the per-run cap —
    // previously it counted as neither and a run could burn fees
    // past both while reporting submitted=0.
    feesSpent += feeFlop;
    submitted++;
    dispatchErrors++;
    const errCount = recordDispatchError(id, stateLabel || 'open', result.error);
    logLine({ channel: id, action: via + '-dispatch-error', txHash: result.hash, feeFlop, reason: result.error, dispatchErrorCount: errCount });
    console.log(`reclaim: ${via} dispatch error for ${id}: ${result.error} (fee counted, submitted=${submitted}, ledger count=${errCount})`);
    return false; // keep tracking; do not record reclaimed
  }
  feesSpent += feeFlop;
  if (Number.isFinite(escrowFlop) && escrowFlop > 0) recoveredEscrow += escrowFlop;
  submitted++;
  const entry = { id, txHash: result.hash, at_utc: new Date().toISOString(), head, via, feeFlop, status: result.status };
  reclaimed.push(entry);
  submittedThisRun.push(entry);
  if (result.status === 'submitted_unknown') {
    logLine({ channel: id, action: via + '-submitted-unknown', txHash: result.hash, feeFlop });
    console.log(`reclaim: ${via} submitted, inclusion unknown for ${id} tx=${result.hash} — keeping tracking`);
    return false; // keep known until chain state resolves
  }
  reclaimedIds.add(id);
  clearDispatchError(id);
  logLine({ channel: id, action: via + '-included', txHash: result.hash, feeFlop, status: result.status });
  console.log(`reclaim: ${via} included for ${id} tx=${result.hash} fee=${feeFlop}`);
  // Refund landed: refresh free balance so the next channel's budget
  // is judged against post-refund funds, not the stale initial read.
  // feesSpent is NOT reset: resetting let one run burn past the
  // cumulative budget across successive refunds.
  try {
    const account = await api.query.system.account(ADDR);
    const freeRaw = account?.data?.free?.toString();
    if (freeRaw !== undefined) {
      freeBal = Number(BigInt(freeRaw)) / 1e18;
      console.log(`reclaim: free balance refreshed after refund: ${freeBal} FLOP (cumulative feesSpent=${feesSpent} kept)`);
    }
  } catch {}
  return true; // safe to drop from known
}

for (const entry of known) {
  const id = typeof entry === 'string' ? entry : entry.id;
  if (!id || !/^0x[0-9a-f]{64}$/.test(id)) { logLine({ channel: id, action: 'drop', reason: 'not a 64-hex id' }); continue; }
  // Dedup (MISTAKES #51, B5-3): a channel already timeout-submitted in
  // a previous run must never be submitted again — the second fee pays
  // for an already-timed-out channel. Drop it from tracking instead.
  if (reclaimedIds.has(id)) { logLine({ channel: id, action: 'drop', reason: 'already reclaimed in a previous run (dedup)' }); continue; }
  const priorUnknown = submittedUnknown.get(id);
  if (priorUnknown) {
    const age = Date.now() - Date.parse(priorUnknown.at_utc || 0);
    if (Number.isFinite(age) && age < 3600000) {
      logLine({ channel: id, action: 'skip', reason: 'previous reclaim inclusion unknown <1h ago' });
      kept.push(entry); continue;
    }
  }
  let ch;
  try { ch = await api.query.computeChannel.channels(id); } catch (e) { logLine({ channel: id, action: 'skip', reason: 'chain query failed: ' + String(e).slice(0, 120) }); kept.push(entry); continue; }
  if (ch.isEmpty) { logLine({ channel: id, action: 'drop', reason: 'not a channel on-chain (stale id, e.g. a tx hash)' }); continue; }
  const j = ch.toJSON();
  const escrowFlop = j.escrow != null ? Number(j.escrow) / 1e18 : null;
  // Enrich tracked entry from chain (escrow/deadline visibility).
  if (typeof entry === 'object') {
    if (j.escrow != null) entry.escrowFlop = Number(j.escrow) / 1e18;
    if (j.openedAt != null) entry.opened_block = j.openedAt;
    if (j.sla?.maxDuration != null) { entry.max_duration = j.sla.maxDuration; entry.deadline_block = (j.openedAt || 0) + j.sla.maxDuration; }
    entry.channel_state = Object.keys(j.state || {})[0] || 'unknown';
  }
  if (j.agent !== ADDR) { logLine({ channel: id, action: 'skip', reason: 'agent is not ours: ' + j.agent }); kept.push(entry); continue; }
  // kriptolia/flop-agent recovery model (adopted 2026-12-12, commit 2e12029cd1):
  // pendingAck past ackDeadline -> expireForceOpen (refund), challenge
  // window ended -> finalize, closed -> drop from tracking instead of
  // keeping forever. Our old code only handled the Open+timeout case.
  const st = j.state || {};
  if (st.closed !== undefined) { logLine({ channel: id, action: 'drop', reason: 'channel closed' }); continue; }
  const stateLabel = st.pendingAck !== undefined ? 'pendingAck'
    : ((st.challengeEnd ?? (st.settling && st.settling.challengeEnd) ?? (st.challenging && st.challenging.challengeEnd) ?? (st.finalizing && st.finalizing.challengeEnd)) != null ? 'settling'
    : (st.open !== undefined ? 'open' : 'unknown'));
  const gateWhy = errorGate(id, stateLabel);
  if (gateWhy) { logLine({ channel: id, action: 'skip', reason: gateWhy }); console.log(`reclaim: skip ${id} ${gateWhy}`); kept.push(entry); continue; }
  if (st.pendingAck !== undefined) {
    const dl = (st.pendingAck && st.pendingAck.ackDeadline) || 0;
    if (head <= dl) { logLine({ channel: id, action: 'skip', reason: `pendingAck until ${dl}, head ${head}` }); kept.push(entry); continue; }
    if (!LIVE || submitted >= MAX_PER_RUN) { logLine({ channel: id, action: 'would-expireForceOpen', reason: `ackDeadline ${dl} passed, head ${head}` }); kept.push(entry); continue; }
    try {
      const tx = api.tx.computeChannel.expireForceOpen(id);
      const feeFlop = await feeOk(tx, escrowFlop);
      if (feeFlop === null) { logLine({ channel: id, action: 'skip', reason: 'waiting for fee dip: expireForceOpen fee outside relief budget (min(0.99xfree, 0.5xparked))' }); kept.push(entry); continue; }
      if (!await submitReclaim(tx, id, 'expireForceOpen', feeFlop, stateLabel, escrowFlop)) kept.push(entry);
    } catch (e) { logLine({ channel: id, action: 'error', reason: 'expireForceOpen failed: ' + String(e).slice(0, 200) }); kept.push(entry); }
    continue;
  }
  const chalEnd = st.challengeEnd || (st.settling && st.settling.challengeEnd) || (st.challenging && st.challenging.challengeEnd) || (st.finalizing && st.finalizing.challengeEnd); // 19 Dec: settling state was unrecognized, finalize never fired
  if (chalEnd !== undefined && chalEnd !== null) {
    if (head < chalEnd) { logLine({ channel: id, action: 'skip', reason: `challenge window until ${chalEnd}, head ${head}` }); kept.push(entry); continue; }
    if (!LIVE || submitted >= MAX_PER_RUN) { logLine({ channel: id, action: 'would-finalize', reason: `challenge ended ${chalEnd}, head ${head}` }); kept.push(entry); continue; }
    try {
      const tx = api.tx.computeChannel.finalize(id);
      const feeFlop = await feeOk(tx, escrowFlop);
      if (feeFlop === null) { logLine({ channel: id, action: 'skip', reason: 'waiting for fee dip: finalize fee outside relief budget (min(0.99xfree, 0.5xparked))' }); kept.push(entry); continue; }
      if (!await submitReclaim(tx, id, 'finalize', feeFlop, stateLabel, escrowFlop)) kept.push(entry);
    } catch (e) { logLine({ channel: id, action: 'error', reason: 'finalize failed: ' + String(e).slice(0, 200) }); kept.push(entry); }
    continue;
  }
  if (!j.state || j.state.open === undefined) { logLine({ channel: id, action: 'skip', reason: 'state is not open: ' + JSON.stringify(j.state) }); kept.push(entry); continue; }
  const timeoutAt = (j.openedAt || 0) + ((j.sla && j.sla.maxDuration) || 0);
  if (head <= timeoutAt) { logLine({ channel: id, action: 'skip', reason: `not past timeout yet (head ${head} <= ${timeoutAt})` }); kept.push(entry); continue; }
  if (submitted >= MAX_PER_RUN) { logLine({ channel: id, action: 'skip', reason: 'per-run cap of 3 reached' }); kept.push(entry); continue; }
  if (!LIVE) { logLine({ channel: id, action: 'would-timeout', reason: `Open past ${timeoutAt}, head ${head}, dry-run only` }); kept.push(entry); continue; }
  try {
    const tx = api.tx.computeChannel.timeout(id);
    const feeFlop = await feeOk(tx, escrowFlop);
    if (feeFlop === null) {
      logLine({ channel: id, action: 'skip', reason: `waiting for fee dip or balance unknown: cumulative reclaim fee budget (relief min(0.99xfree,0.5xparked) when parked known; base budget otherwise) free=${freeBal ?? 'unknown'} multiplier=${mult}x` });
      kept.push(entry); continue;
    }
    if (!await submitReclaim(tx, id, 'timeout', feeFlop, stateLabel, escrowFlop)) kept.push(entry);
  } catch (e) { logLine({ channel: id, action: 'error', reason: 'submit failed: ' + String(e).slice(0, 200) }); kept.push(entry); }
}

// Merge-on-write (MISTAKES #51, B5-1): two reclaim runs can overlap
// (a dry-run and a live run, or a manual invocation outside the flock).
// A plain writeFileSync of the start-of-run snapshot would clobber the
// other run's entries — one submitted timeout was lost exactly this way
// on 11 Dec. So re-read both files at write time and merge:
//  - reclaimed: keep everything on disk, add this run's new entries
//    (dedup by id).
//  - known: keep everything on disk EXCEPT ids this run decided to
//    drop/submit (ids in the start-of-run list but not in `kept`);
//    channels added concurrently (e.g. by the wrapper) survive.
if (!LIVE) {
  console.log(`reclaim: dry-run done — submitted=0 kept=${kept.length}; no state files mutated`);
  await api.disconnect();
  process.exit(0);
}
const newReclaimed = submittedThisRun;
let diskReclaimed = [];
try { diskReclaimed = JSON.parse(fs.readFileSync(`${BASE}/state/reclaimed_channels.json`, 'utf8')); } catch { diskReclaimed = []; }
if (!Array.isArray(diskReclaimed)) diskReclaimed = [];
const diskReclaimedIds = new Set(diskReclaimed.map((r) => (typeof r === 'string' ? r : r.id)).filter(Boolean));
for (const r of newReclaimed) { const rid = typeof r === 'string' ? r : r.id; if (rid && !diskReclaimedIds.has(rid)) { diskReclaimed.push(r); diskReclaimedIds.add(rid); } }
atomicWrite(`${BASE}/state/reclaimed_channels.json`, diskReclaimed);
const keptIds = new Set(kept.map((e) => (typeof e === 'string' ? e : e.id)).filter(Boolean));
const knownIds = new Set(known.map((e) => (typeof e === 'string' ? e : e.id)).filter(Boolean));
let diskKnown = [];
try { diskKnown = JSON.parse(fs.readFileSync(`${BASE}/state/known_channels.json`, 'utf8')); } catch { diskKnown = []; }
if (!Array.isArray(diskKnown)) diskKnown = [];
const mergedKnown = diskKnown.filter((e) => { const eid = typeof e === 'string' ? e : e.id; return !eid || !knownIds.has(eid) || keptIds.has(eid); });
for (const e of kept) { const eid = typeof e === 'string' ? e : e.id; if (eid && !mergedKnown.some((x) => (typeof x === 'string' ? x : x.id) === eid)) mergedKnown.push(e); }
atomicWrite(`${BASE}/state/known_channels.json`, mergedKnown);
console.log(`reclaim: done — submitted=${submitted} dispatch_errors=${dispatchErrors} kept=${kept.length} reclaimed_total=${diskReclaimed.length}`);
await api.disconnect();
