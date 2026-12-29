#!/usr/bin/env node
// tip-open.test.mjs — offline mock proof for #141 (no network,
// no secrets, no spend). Extracts the ACTUAL tippedOpenApi
// helper text from both bridges and asserts: tip 0.1 + era 32
// injected ONLY on computeChannel.openChannel /
// openChannelWithOffer (signAsync + both signAndSend shapes),
// absent on timeout/forceSettle/finalize/forceOpen/
// openChannelWithProfiledOffer/other pallets, reads pass
// through unwrapped, RPC-rotate re-wrap still tips, and SDK
// 0.19.0 sessionRouteKey (info() path) accepts the bridge's
// normalized Uint8Array enclaveKey and throws on Array/hex/
// undefined/31-byte. Usage:
//   node tip-open.test.mjs [sdkNodeModulesDir]
// sdkNodeModulesDir default: ./cli/node_modules (must hold
// @flop-labs/sdk 0.19.0 for the sessionRouteKey check; if the
// SDK there is another version the check is reported skipped
// only when FLOP_TIP_TEST_ALLOW_SKIP_SDK=1).
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import assert from 'node:assert';

const BASE = path.dirname(fileURLToPath(import.meta.url));
const TAIL = 'return extrinsic;\n              };\n            },\n          });\n        },\n      });\n    },\n  });\n}';
function extractHelper(file) {
  const src = fs.readFileSync(path.join(BASE, file), 'utf8');
  const start = src.indexOf('const OPEN_TIP_RAW');
  assert(start >= 0, `${file}: OPEN_TIP_RAW not found`);
  const tailAt = src.indexOf(TAIL, start);
  assert(tailAt >= 0, `${file}: helper tail not found`);
  const code = src.slice(start, tailAt + TAIL.length);
  assert(code.includes("new Set(['openChannel', 'openChannelWithOffer'])"), `${file}: method set`);
  assert(!/timeout|forceSettle|finalize/.test(code.split('OPEN_TIP_METHODS')[1].split('\n')[0]), `${file}: no non-open methods`);
  // eslint-disable-next-line no-new-func
  return new Function(`${code}; return { tippedOpenApi, OPEN_TIP_RAW, OPEN_TIP_FLOP, OPEN_ERA_BLOCKS };`)();
}
function extractAsEnclaveKey(file) {
  const src = fs.readFileSync(path.join(BASE, file), 'utf8');
  const m = src.match(/const asEnclaveKey = .*;/);
  assert(m, `${file}: asEnclaveKey not found`);
  // eslint-disable-next-line no-new-func
  return new Function(`${m[0]}; return asEnclaveKey;`)();
}

function mockApi(calls) {
  const mk = (pallet, method) => (...args) => ({
    pallet, method, args,
    async signAsync(account, options) { calls.push({ pallet, method, via: 'signAsync', account, options }); return 'signed'; },
    signAndSend(account, first, second) { calls.push({ pallet, method, via: 'signAndSend', account, options: first, cb: second }); return Promise.resolve(() => {}); },
  });
  // #142 regression: real @polkadot/api ApiPromise.at() reads
  // private #registries; a Proxy that hands out unbound methods
  // throws "Cannot read private member #registries" pre-open.
  // Mock with real private fields at api + section layers.
  class MockSection {
    #secret = 'section-private-ok';
    privateProbe() { return this.#secret; }
  }
  const cc = new MockSection();
  for (const m of ['openChannel', 'openChannelWithOffer', 'openChannelWithProfiledOffer', 'forceOpen', 'timeout', 'forceSettle', 'finalize', 'topUpEscrow']) cc[m] = mk('computeChannel', m);
  class MockApi {
    #registries = 'registries-ok';
    constructor() {
      this.tx = { computeChannel: cc, balances: { transfer: mk('balances', 'transfer') } };
      this.query = { system: { number: async () => 123 } };
      // real api.rpc is a function carrying section objects
      this.rpc = Object.assign(function rpcFn() {}, { chain: { getHeader: async () => ({ number: 7 }) } });
      this.consts = { computeChannel: {} };
      this.registry = { createType: () => ({}) };
      this.genesisHash = { toU8a: () => new Uint8Array(32) };
    }
    async at(hash) { return { query: {}, hash, registries: this.#registries }; }
    disconnect() { return this.#registries; }
  }
  return new MockApi();
}

for (const file of ['run-session-sdk.mjs', 'run-session-sdk-multi.mjs']) {
  const { tippedOpenApi, OPEN_TIP_RAW, OPEN_TIP_FLOP, OPEN_ERA_BLOCKS } = extractHelper(file);
  assert.strictEqual(OPEN_TIP_RAW, 100000000000000000n, `${file} tip raw`);
  assert.strictEqual(OPEN_TIP_FLOP, 0.1);
  assert.strictEqual(OPEN_ERA_BLOCKS, 32);
  const calls = [];
  const raw = mockApi(calls);
  const api = tippedOpenApi(raw);
  // reads pass through identical objects
  assert.strictEqual(api.query, raw.query, `${file} query passthrough`);
  assert.strictEqual(api.rpc.chain, raw.rpc.chain, `${file} rpc.chain survives bind`);
  assert.strictEqual((await api.rpc.chain.getHeader()).number, 7);
  assert.strictEqual(api.consts, raw.consts);
  assert.strictEqual(api.registry, raw.registry);
  assert.strictEqual(api.genesisHash, raw.genesisHash);
  // #142: private-field methods through the Proxy must work
  const atRes = await api.at('0xabc');
  assert.strictEqual(atRes.registries, 'registries-ok', `${file} api.at() private #registries`);
  assert.strictEqual(atRes.hash, '0xabc');
  assert.strictEqual(api.disconnect(), 'registries-ok', `${file} api.disconnect() private`);
  assert.strictEqual(api.tx.computeChannel.privateProbe(), 'section-private-ok', `${file} section private method`);
  assert.strictEqual(api.tx.balances, raw.tx.balances, `${file} other pallet unwrapped`);

  const cb = () => {};
  // open methods: signAndSend(account, cb) shape (SDK watchTransaction keypair path)
  await api.tx.computeChannel.openChannel('a').signAndSend('acct', cb);
  await api.tx.computeChannel.openChannelWithOffer('b').signAndSend('acct', cb);
  // open: signAndSend(account, {signer}, cb) external-signer shape
  await api.tx.computeChannel.openChannelWithOffer('c').signAndSend('acct', { signer: 'ext' }, cb);
  // open: signAsync with + without options
  await api.tx.computeChannel.openChannel('d').signAsync('acct', { nonce: 7 });
  await api.tx.computeChannel.openChannelWithOffer('e').signAsync('acct');
  for (const c of calls) {
    assert.strictEqual(c.options.tip, 100000000000000000n, `${file} ${c.method} tip`);
    assert.strictEqual(c.options.era, 32, `${file} ${c.method} era`);
  }
  assert.strictEqual(calls[2].options.signer, 'ext', 'signer preserved');
  assert.strictEqual(calls[2].cb, cb);
  assert.strictEqual(calls[3].options.nonce, 7, 'nonce preserved');
  assert.strictEqual(calls[0].cb, cb, 'callback shifted correctly');

  // non-open methods: NO tip, NO era injected
  calls.length = 0;
  for (const m of ['timeout', 'forceSettle', 'finalize', 'forceOpen', 'openChannelWithProfiledOffer', 'topUpEscrow']) {
    await api.tx.computeChannel[m]('x').signAndSend('acct', cb);
    await api.tx.computeChannel[m]('x').signAsync('acct', { nonce: 1 });
  }
  await api.tx.balances.transfer('x').signAndSend('acct', cb);
  for (const c of calls) {
    assert(!('tip' in (c.options ?? {})) || c.options?.tip === undefined, `${file} ${c.method} must not tip: ${JSON.stringify(c.options)}`);
    assert(!('era' in (c.options ?? {})) || c.options?.era === undefined, `${file} ${c.method} must not era`);
    if (c.via === 'signAndSend') assert.strictEqual(c.options, cb, `${file} ${c.method} signAndSend untouched`);
  }

  // RPC-rotate rebuild: fresh raw api re-wrapped still tips
  const calls2 = [];
  const api2 = tippedOpenApi(mockApi(calls2));
  await api2.tx.computeChannel.openChannelWithOffer('r').signAndSend('acct', cb);
  assert.strictEqual(calls2[0].options.tip, 100000000000000000n, `${file} rotate re-wrap tip`);
  assert.strictEqual(calls2[0].options.era, 32);
  console.log(`${file}: tip/era open-only mock PASS`);
}

// enclaveKey normalization + SDK 0.19.0 info() route key
const asEnclaveKey = extractAsEnclaveKey('run-session-sdk-multi.mjs');
const arr = Array.from({ length: 32 }, (_, i) => i + 1);
const normalized = asEnclaveKey(arr);
assert(normalized instanceof Uint8Array && normalized.length === 32, 'normalized Uint8Array');
assert.strictEqual(asEnclaveKey(normalized), normalized, 'Uint8Array passthrough');

const nm = process.argv[2] || path.join(BASE, 'cli', 'node_modules');
const sdkPkg = path.join(nm, '@flop-labs', 'sdk', 'package.json');
const sdkVer = fs.existsSync(sdkPkg) ? JSON.parse(fs.readFileSync(sdkPkg, 'utf8')).version : null;
if (sdkVer !== '0.19.0') {
  if (process.env.FLOP_TIP_TEST_ALLOW_SKIP_SDK === '1') {
    console.log(`sessionRouteKey check SKIPPED (sdk at ${nm} is ${sdkVer}, need 0.19.0)`);
  } else {
    assert.fail(`sdk at ${nm} is ${sdkVer}, need exact 0.19.0 for sessionRouteKey check`);
  }
} else {
  const { sessionRouteKey } = await import(pathToFileURL(path.join(nm, '@flop-labs', 'sdk', 'dist', 'compute-channel', 'session-auth.js')).href);
  assert.strictEqual(typeof sessionRouteKey, 'function');
  assert.match(sessionRouteKey(normalized), /^0x[0-9a-f]{64}$/, 'info route key from normalized Uint8Array');
  assert.match(sessionRouteKey(new Uint8Array(32).fill(9)), /^0x(?:09){32}$/);
  for (const bad of [arr, '0x' + '11'.repeat(32), undefined, new Uint8Array(31), new Uint8Array(33)]) {
    assert.throws(() => sessionRouteKey(bad), TypeError, `sessionRouteKey must throw on ${typeof bad}`);
  }
  console.log('sdk 0.19.0 sessionRouteKey enclaveKey Uint8Array path PASS');
}
console.log('tip-open.test.mjs ALL PASS');
