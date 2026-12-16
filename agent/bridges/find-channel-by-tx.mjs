// find-channel-by-tx.mjs — recover channel ids for the timeout reclaim.
// The CLI session output is the normal source of channel ids; when a
// session dies before writing session.json, the id can be read back from
// the ChannelOpened event in the open extrinsic's block instead of
// re-scanning the whole channel map.
//
// Usage:
//   node find-channel-by-tx.mjs <open-tx-hash> [agent] [block-hash]
//     Single tx: prints computeChannel events in that block; the
//     ChannelOpened event for our agent carries the channel id.
//   node find-channel-by-tx.mjs --scan [agent] [max-txs]
//     Scan mode (P7, 10 Dec 2026): lists our agent's recent openChannel
//     txs from flopscan, recovers any channel id missing from
//     state/known_channels.json via the ChannelOpened event in each
//     tx's block, confirms it exists on-chain, and appends it.
//     Read-only: submits nothing. The loop's reclaim-timeout.mjs --live
//     (called every cycle, timeout 180) does the actual timeout reclaim.
//     Run on demand or from the 2h health check, not every cycle.
import fs from 'node:fs';
import { fileURLToPath } from 'node:url';
import path from 'node:path';

// BASE resolves from this script's own directory (not a hardcoded
// /opt/flop-agent). FLOP_BASE env still overrides. BUGFIX 12 Dec 2026
// (MISTAKES #51): the old hardcoded BASE meant agents 02-10 read/wrote
// agent-01's known_channels.json and logs and loaded agent-01's
// claim-deps. ADDR is overridable via argv[3] or FLOP_ADDR env.
const BASE = process.env.FLOP_BASE || path.dirname(fileURLToPath(import.meta.url));
function identityAddress() {
  try {
    return fs.readFileSync(BASE + '/keys/.identity', 'utf8').split(/\r?\n/)[0].trim();
  } catch { return ''; }
}
const ADDR = process.argv[3] || process.env.FLOP_ADDR || process.env.AGENT || identityAddress() || '';
if (!ADDR) { console.log('ERROR: no agent address (argv, FLOP_ADDR/AGENT env, or keys/.identity)'); process.exit(2); }
const modPath = BASE + '/claim-deps/node_modules';
const { ApiPromise, WsProvider } = await import(modPath + '/@polkadot/api/index.js');
// WS connect can stall indefinitely (same class of stall that wedged the
// loop's reclaim call for 73 min on 10 Dec 2026) — fail fast after 60s
// instead of hanging with no output. The loop wraps its reclaim call in
// `timeout 180` for the same reason; this tool has no caller timeout.
// Chain RPC: the network's own wss://testnet.flop.network 429s
// ("Too many connections") from a shared egress IP
// and the SDK retries a 429
// forever, so the call hangs instead of failing. PublicNode's public
// testnet RPC is the default (WS open 0.11s, 27 peers).
// Override with FLOP_RPC_URL.
const RPC_URL = process.env.FLOP_RPC_URL || 'wss://flop-testnet-rpc.publicnode.com';
let api = null;
for (let attempt = 0; attempt < 3 && !api; attempt++) {
  try {
    api = await Promise.race([
      ApiPromise.create({ provider: new WsProvider(RPC_URL) }),
      new Promise((_, reject) => setTimeout(() => reject(new Error('WS connect timeout after 60s')), 60000)),
    ]);
  } catch (e) {
    const msg = String(e?.message || e);
    if (/genesis|runtime.*incompat|spec.?version/i.test(msg)) {
      console.error('RUNTIME_INCOMPATIBLE/GENESIS_MISMATCH:', msg);
      process.exit(1);
    }
    if (attempt === 2) {
      console.error('ERROR: cannot connect to ' + RPC_URL + ' after 3 attempts:', msg);
      process.exit(1);
    }
    await new Promise((r) => setTimeout(r, [2000, 5000][attempt]));
  }
}
{
  const genesis = api.genesisHash?.toString()?.toLowerCase();
  const expected = '0x0000000000000000000000000000000000000000000000000000000000000000';
  if (genesis && genesis !== expected) {
    console.error(`GENESIS_MISMATCH ${genesis} != expected`);
    await api.disconnect().catch(() => {});
    process.exit(1);
  }
}

function channelIdFromEvents(events, addr) {
  // ChannelOpened data: [channelId, agent, miner, escrow, modelHash]
  // ForceOpenRequested data: [channelId, agent, miner, escrow, block]
  // — a force-open emits ForceOpenRequested in its own block and the
  // ChannelOpened event only lands when the miner accepts (possibly a
  // later block), so the requested id is the one to recover; --scan
  // confirms it exists on-chain before recording it.
  for (const { event } of events) {
    if (event.section !== 'computeChannel') continue;
    if (event.method !== 'ChannelOpened' && event.method !== 'ForceOpenRequested') continue;
    const data = (event.toJSON().data || []);
    if (data[1] === addr) return { id: data[0], miner: data[2] };
  }
  return null;
}

if (process.argv[2] === '--scan') {
  const maxTxs = parseInt(process.argv[4] || '30', 10) || 30;
  const knownPath = BASE + '/state/known_channels.json';
  let known = [];
  try { known = JSON.parse(fs.readFileSync(knownPath, 'utf8')); } catch { known = []; }
  if (!Array.isArray(known)) known = [];
  const have = new Set(known.map((e) => e.id));
  let reclaimed = [];
  try { reclaimed = JSON.parse(fs.readFileSync(BASE + '/state/reclaimed_channels.json', 'utf8')); } catch { reclaimed = []; }
  const reclaimedIds = new Set((Array.isArray(reclaimed) ? reclaimed : [])
    .filter((r) => typeof r === 'string' || r.status !== 'submitted_unknown')
    .map((r) => (typeof r === 'string' ? r : r.id)).filter(Boolean));
  const res = await fetch(`https://testnet.flopscan.io/api/accounts/${ADDR}/transactions`, {
    headers: { 'User-Agent': 'Mozilla/5.0' },
    signal: AbortSignal.timeout(30000),
  });
  const txs = await res.json();
  // flopscan's Era-T reader flaps ("Era-T reader unavailable" as a
  // non-array error body) — a failed lookup must NOT masquerade as
  // "0 recent openChannel txs" (11 Dec 2026: the first scan of the
  // day printed 0 and hid a live 1.48 FLOP channel; the re-run found
  // it). Bail out without touching known_channels.json.
  if (!Array.isArray(txs)) {
    console.log(`scan: flopscan transactions lookup failed — non-array response: ${JSON.stringify(txs).slice(0, 200)} — NOT rewriting known_channels.json, retry later`);
    await api.disconnect();
    process.exit(1);
  }
  const opens = txs.filter(
    (t) => t.section === 'computeChannel' && (String(t.method || '').startsWith('openChannel') || String(t.method || '') === 'forceOpen') && t.sender === ADDR && t.success !== false,
  ).slice(0, maxTxs);
  console.log(`scan: ${opens.length} recent openChannel txs for ${ADDR.slice(0, 12)}..., ${have.size} ids already known`);
  let added = 0, skipped = 0;
  for (const tx of opens) {
    const events = await api.query.system.events.at(tx.blockHash);
    const found = channelIdFromEvents(events, ADDR);
    if (!found || !found.id) { console.log(`scan: ${tx.hash.slice(0, 18)}... no ChannelOpened event for our agent`); continue; }
    if (have.has(found.id) || reclaimedIds.has(found.id)) { skipped++; continue; }
    const ch = await api.query.computeChannel.channels(found.id);
    if (ch.isEmpty) { console.log(`scan: ${found.id.slice(0, 18)}... not a channel on-chain, skipping`); continue; }
    const channelJson = ch.toJSON();
    if (channelJson?.state?.closed !== undefined) { skipped++; continue; }
    if (channelJson?.agent && channelJson.agent !== ADDR) { skipped++; continue; }
    known.push({ id: found.id, first_seen_utc: new Date().toISOString(), miner: found.miner || '', recovered_from: `reclaim-scan:${tx.hash}` });
    have.add(found.id);
    added++;
    console.log(`scan: recovered ${found.id} (miner ${(found.miner || '').slice(0, 12)}..., tx ${tx.hash.slice(0, 18)}...)`);
  }
  // Merge-on-write (MISTAKES #51, B5-4): re-read known_channels.json at
  // write time and merge, so a concurrent reclaim run's removals are not
  // clobbered by this scan's start-of-run snapshot.
  let diskKnown = [];
  try { diskKnown = JSON.parse(fs.readFileSync(knownPath, 'utf8')); } catch { diskKnown = []; }
  if (!Array.isArray(diskKnown)) diskKnown = [];
  const diskIds = new Set(diskKnown.map((e) => e.id).filter(Boolean));
  for (const e of known) { if (e.id && !diskIds.has(e.id)) { diskKnown.push(e); diskIds.add(e.id); } }
  const tmpKnown = knownPath + '.tmp.' + process.pid;
  fs.writeFileSync(tmpKnown, JSON.stringify(diskKnown, null, 2));
  fs.renameSync(tmpKnown, knownPath);
  console.log(`scan: done — added=${added} already-known=${skipped} known_total=${diskKnown.length}`);
  await api.disconnect();
  process.exit(0);
}

const TX = process.argv[2];
if (!TX || !/^0x[0-9a-f]{64}$/.test(TX)) { console.log('usage: node find-channel-by-tx.mjs <open-tx-hash> [agent] [block-hash] | node find-channel-by-tx.mjs --scan [agent] [max-txs]'); process.exit(2); }

// Find the extrinsic in the chain: scan recent finalized blocks is too
// slow, so use the tx's block via the RPC if the node exposes it, else
// fall back to the block hash recorded in flopscan-txs-after.json.
let blockHash = process.argv[4] || null;
if (!blockHash) {
  // No direct tx->block lookup on this RPC; caller must pass the block hash.
  console.log('ERROR: pass the open extrinsic block hash as 4th arg (from flopscan-txs-after.json)');
  process.exit(2);
}
const events = await api.query.system.events.at(blockHash);
const found = [];
events.forEach(({ event }) => {
  if (event.section !== 'computeChannel') return;
  const j = event.toJSON();
  const data = JSON.stringify(j);
  if (data.includes(ADDR.slice(0, 12))) found.push(j);
  console.log(`event: ${event.section}.${event.method} ${JSON.stringify(j.data || j).slice(0, 400)}`);
});
console.log('matching computeChannel events for our agent:', found.length);
await api.disconnect();
