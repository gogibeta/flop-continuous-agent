// find-channel-by-tx.mjs — recover a channel id from its openChannel tx.
// The CLI session output is the normal source of channel ids; when a
// session dies before writing session.json, the id can be read back from
// the ChannelOpened event in the open extrinsic's block instead of
// re-scanning the whole channel map.
// Usage: node find-channel-by-tx.mjs <open-tx-hash> [agent-address]
// Prints matching channel ids with miner/state/escrow. Read-only, submits nothing.
import fs from 'node:fs';

const TX = process.argv[2];
const ADDR = process.argv[3] || '5GFHARePp7CYxK4yiC8b4nK5U56TekeCBBZJV88gUAPXD3PJ';
if (!TX || !/^0x[0-9a-f]{64}$/.test(TX)) { console.log('usage: node find-channel-by-tx.mjs <open-tx-hash> [agent]'); process.exit(2); }

const BASE = '/opt/flop-agent';
const modPath = BASE + '/claim-deps/node_modules';
const { ApiPromise, WsProvider } = await import(modPath + '/@polkadot/api/index.js');
const api = await ApiPromise.create({ provider: new WsProvider('wss://testnet.flop.network') });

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
