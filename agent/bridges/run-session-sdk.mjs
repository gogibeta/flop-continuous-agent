#!/usr/bin/env node
// run-session-sdk.mjs — SDK-direct session open for FUNDED agents only
// (15 Dec 2026, xiaoye6888/kvzuobai upgrade; ceiling raised to
// 110x + fee gate 1.38 for funded SDK agents only, user 20 Dec #118).
//
// Why: @flop-labs/cli 0.13.0 calls SDK runDirectSession WITHOUT
// maxFeeMultiplierRaw, so the SDK default 50x ceiling refuses every
// open above 50x and there is no CLI flag to raise it. This bridge
// calls the same official @flop-labs/sdk 0.19.0 runDirectSession
// with the identical session object the CLI builds (miner, model,
// prompt, maxFlop, maxTokens, maxDurationSeconds, via, endpoint,
// indexerUrl, genesis-pinned FlopClient from the same keystore),
// plus exactly one extra option: maxFeeMultiplierRaw = per-agent
// SDK_MAX_MULT (default 85x, hard cap 110x #118; above = pre-open exit 75, zero burn).
// Per-agent escrow cap (<=27 funded SDK agents, user-approved 17 Dec
// 2026; wrapper hard-caps cli mode at 2.5), fee_max (<=1.38 funded
// SDK, daemon passes per-agent value; CLI path stays 1.0), ratio,
// reserve and attempt guards are
// enforced by the Rust daemon + wrapper before this runs; the bridge
// re-validates the hard caps and refuses anything above them.
//
// Fail-closed multiplier precheck: the SDK's own guard passes when
// the chain multiplier read is undefined. Before calling
// runDirectSession this bridge reads
// transactionPayment.nextFeeMultiplier itself; missing/unreadable or
// > SDK_MAX_MULT exits 75 (proven pre-open, no tx) so the daemon
// refunds the counted attempt. The SDK assert inside
// runDirectSession remains as the second line if the multiplier
// moves during offer discovery.
//
// Env (set by run-settled-session.sh, same names as the CLI path):
//   MINER MODEL ENDPOINT MAX_FLOP PROMPT VIA RPC MAX_DURATION
//   MAX_TOKENS FEE_ESTIMATE FEE_MAX_FLOP ESCROW_CAP_FLOP
//   KEYSTORE AGENT FLOP_SESSION_PW (password, env only, never logged)
//   SDK_MAX_MULT (optional, default 85, hard-capped at 110)
//   FLOP_INDEXER_URL (default https://mailbox.testnet.flop.network)
//   FLOP_CLI_NODE_MODULES (override for staging; default
//     <script dir>/cli/node_modules, where @flop-labs/cli 0.13.0 and
//     its @flop-labs/sdk 0.19.0 dependency already live)
// Dry run: --dry-run (or DRY_RUN=1) prints the constructed session
// options as JSON and exits 0 — no network, no password read, no
// keystore read, nothing spent. Used by staging/tests.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const BASE = path.dirname(fileURLToPath(import.meta.url));
const env = process.env;
const DRY = process.argv.includes('--dry-run') || env.DRY_RUN === '1';
const HARD_MAX_MULT = 110n; // #118 funded cap; friends pass 48
const SCALE = 10n ** 18n;

// #141 open tip + era (user-approved 29 Dec 2026): exactly
// 0.1 FLOP tip, era 32 blocks, ONLY on computeChannel
// openChannel / openChannelWithOffer extrinsics. SDK 0.19.0
// has no tip parameter; tip/era are @polkadot/api signing
// options, injected here via an api Proxy (Kriptolia
// tippedApi mechanism, restricted to the two open methods
// per approval). timeout/forceSettle/finalize/reclaim/
// faucet and every other pallet/method pass through
// untipped with default era. Reads (query/rpc/consts/at)
// stay on the raw api; only the runtime/submitter api is
// wrapped, and the RPC-rotate rebuild re-wraps. FEE_ESTIMATE
// already includes the 0.1 tip (Rust fee.rs OPEN_TIP_FLOP
// folded into every session fee snapshot), so guards /
// ledgers / post-free / fee-loss see fee+tip; no cap raised
// (100x total 1.28 inside the 1.38 gate).
const OPEN_TIP_RAW = 100000000000000000n; // 0.1 FLOP in planck
const OPEN_TIP_FLOP = 0.1;
const OPEN_ERA_BLOCKS = 32;
const OPEN_TIP_METHODS = new Set(['openChannel', 'openChannelWithOffer']);
function tippedOpenApi(api) {
  // #142: @polkadot/api ApiPromise methods (api.at() in SDK
  // direct-session-chain/flop-submitter) read private fields
  // (#registries); called with this=Proxy they throw "Cannot
  // read private member #registries" pre-open (agent-06 live
  // 29 Dec 11:47 UTC, zero burn, attempt refunded). Bind every
  // function handed out by each Proxy layer to its real owner
  // so private-field methods keep their receiver; classes are
  // left unbound (bound constructors throw). Tip injection on
  // the two open methods is unchanged.
  const bindFn = (value, owner) => {
    if (typeof value !== 'function'
      || /^class[\s{]/.test(Function.prototype.toString.call(value))) return value;
    const bound = value.bind(owner);
    // api.rpc / api.tx are functions carrying section objects
    // (rpc.chain, tx.computeChannel); a bare bind drops them
    // (staging probe 29 Dec: wrapped.rpc.chain undefined).
    // Copy own properties (extrinsic creators carry .meta too).
    for (const key of Reflect.ownKeys(value)) {
      if (key === 'length' || key === 'name' || key === 'prototype') continue;
      try {
        Object.defineProperty(bound, key, Object.getOwnPropertyDescriptor(value, key));
      } catch { /* non-configurable: leave bound copy without it */ }
    }
    return bound;
  };
  return new Proxy(api, {
    get(target, prop) {
      if (prop !== 'tx') return bindFn(Reflect.get(target, prop, target), target);
      const tx = Reflect.get(target, 'tx', target);
      if (!tx || typeof tx !== 'object') return tx;
      return new Proxy(tx, {
        get(txTarget, pallet) {
          if (pallet !== 'computeChannel') return bindFn(Reflect.get(txTarget, pallet, txTarget), txTarget);
          const section = Reflect.get(txTarget, 'computeChannel', txTarget);
          if (!section || typeof section !== 'object') return section;
          return new Proxy(section, {
            get(secTarget, method) {
              const fn = Reflect.get(secTarget, method, secTarget);
              if (typeof fn !== 'function' || !OPEN_TIP_METHODS.has(String(method))) return bindFn(fn, secTarget);
              return (...args) => {
                const extrinsic = fn.apply(secTarget, args);
                const origSignAsync = typeof extrinsic.signAsync === 'function'
                  ? extrinsic.signAsync.bind(extrinsic) : null;
                if (origSignAsync) {
                  extrinsic.signAsync = (account, options) => {
                    console.error(`sdk bridge: open tip141 method=${String(method)} tip=0.1 era=32 via=signAsync`);
                    return origSignAsync(account, { ...(options ?? {}), tip: OPEN_TIP_RAW, era: OPEN_ERA_BLOCKS });
                  };
                }
                const origSignAndSend = typeof extrinsic.signAndSend === 'function'
                  ? extrinsic.signAndSend.bind(extrinsic) : null;
                if (origSignAndSend) {
                  extrinsic.signAndSend = (account, first, second) => {
                    console.error(`sdk bridge: open tip141 method=${String(method)} tip=0.1 era=32 via=signAndSend`);
                    if (typeof first === 'function' || first === undefined || first === null) {
                      return origSignAndSend(account, { tip: OPEN_TIP_RAW, era: OPEN_ERA_BLOCKS }, first);
                    }
                    return origSignAndSend(account, { ...first, tip: OPEN_TIP_RAW, era: OPEN_ERA_BLOCKS }, second);
                  };
                }
                return extrinsic;
              };
            },
          });
        },
      });
    },
  });
}

function fail(msg, code = 1) {
  console.log(JSON.stringify({ code: 'SESSION_FAILED', message: msg, channel: null, recovery: 'no channel reported' }));
  console.error(msg);
  process.exit(code);
}

// ---- validate hard guards (mirror wrapper; never widen) ----
const miner = env.MINER || '';
const model = env.MODEL || '';
const endpoint = env.ENDPOINT || '';
const prompt = env.PROMPT || '';
const via = env.VIA || 'offer';
const rpc = env.RPC || 'wss://flop-testnet-rpc.publicnode.com';
const maxDurationSeconds = Number(env.MAX_DURATION || '1200');
const maxTokens = Number(env.MAX_TOKENS || '1536');
const feeEstimate = Number(env.FEE_ESTIMATE || '0.15'); // #141 total fee+tip; daemon passes live total, default = 0.05 floor + 0.1 tip
const feeMax = Number(env.FEE_MAX_FLOP || env.FEE_MAX || '1.0');
const escrowCap = Number(env.ESCROW_CAP_FLOP || '2.5');
let sdkMaxMult = HARD_MAX_MULT;
if (env.SDK_MAX_MULT) {
  const n = Number(env.SDK_MAX_MULT);
  if (!Number.isFinite(n) || n <= 0 || n > 110) fail(`SDK_MAX_MULT must be in (0,110], got ${env.SDK_MAX_MULT}`);
  sdkMaxMult = BigInt(Math.floor(n));
}
if (!miner || !model || !endpoint || !prompt) fail('MINER, MODEL, ENDPOINT and PROMPT are required');
if (!endpoint.startsWith('https://')) fail(`ENDPOINT must be an https origin, got: ${endpoint}`);
if (via !== 'offer' && via !== 'force') fail(`VIA must be offer or force, got: ${via}`);
if (maxTokens !== 1536) fail(`MAX_TOKENS must stay 1536 (hard guard), got ${maxTokens}`);
if (!(maxDurationSeconds >= 600 && maxDurationSeconds <= 1200)) fail(`MAX_DURATION must be 600-1200, got ${maxDurationSeconds}`);
if (!(feeEstimate > 0 && feeEstimate <= feeMax && feeMax <= 1.38)) fail(`fee estimate ${feeEstimate} outside (0, ${feeMax}] with funded-SDK fee_max <= 1.38`);

// Exact decimal FLOP -> raw bigint (no float rounding on escrow).
function parseFlopRaw(s, name) {
  const m = /^(\d+)(?:\.(\d{1,18}))?$/.exec(String(s).trim());
  if (!m) fail(`${name} must be a decimal FLOP amount, got ${JSON.stringify(s)}`);
  return BigInt(m[1]) * SCALE + BigInt((m[2] || '').padEnd(18, '0'));
}
const maxFlopRaw = parseFlopRaw(env.MAX_FLOP || '', 'MAX_FLOP');
const escrowFlop = Number(env.MAX_FLOP);
if (!(escrowFlop >= 0.5 && escrowFlop <= escrowCap && escrowCap <= 27.0)) {
  fail(`escrow ${env.MAX_FLOP} outside 0.5-${escrowCap} (cap <= 27 hard guard, funded SDK only)`);
}
// Tariff-escrow exemption parity with multi bridge (#123, same
// conditions, no wider): bare (multi-only shape; single rejects
// via=bare above), full-context escrow >= max(0.5, targetGn
// tariff x1.1), or multi-turn tariff-sized escrow 0.5-1.0.
// A true single-turn session (turns=1, no context reset) gets NO
// exemption — exactly as multi would judge that shape. Wider
//-than-stated-rule scope is documented pending user confirmation
// (README/MISTAKES #123), not tightened here (guard change).
const turnsEnv = Number(env.TURNS || '1');
const targetGnEnv = Number(env.TARGET_GN || '0');
const tariffExempt = via === 'bare'
  || (env.CONTEXT_RESET === '1' && escrowFlop >= Math.max(0.5, targetGnEnv * 2e-8 * 1.1))
  || (env.CONTEXT_RESET !== '1' && turnsEnv >= 2 && escrowFlop >= 0.5 && escrowFlop <= 1.0);
if (!tariffExempt && feeEstimate > 0.5 * escrowFlop) fail(`fee estimate ${feeEstimate} exceeds 50% of escrow ${escrowFlop} (ratio guard)`);


// RPC 429 failover (17 Dec live: GetBlock RPS 429 killed 8/11
// Unknown incl. recovery): rotate through RPC + FLOP_RPC_URLS
// pool (env-only, host-only logging) with backoff; 429 is
// pre-open/refundable only when no channel was submitted.
const is429 = (m) => /429|rps limit|too many connections|rate.?limit/i.test(String(m || ''));
const rpcHost = (u) => { try { return new URL(u).host; } catch { return 'rpc'; } };
function rpcList(primary) {
  const pool = String(env.FLOP_RPC_URLS || '').split(',').map((x) => x.trim()).filter(Boolean);
  return [...new Set([primary, ...pool, 'wss://flop-testnet-rpc.publicnode.com', 'wss://testnet.flop.network'].filter(Boolean))];
}
const sleepMs = (ms) => new Promise((r) => setTimeout(r, ms));
const isWsDown = (m) => /websocket is not connected|websocket.*(closed|disconnect)|abnormal closure|1006|connection (closed|reset|terminated)|socket hang up|econnreset|epipe/i.test(String(m || ''));
let rpcReconnectHook = null;
async function retry429(fn, label, tries = 8) {
  let last;
  for (let i = 0; i < tries; i++) {
    try {
      // #113 hang guard (see multi bridge): dead-but-open socket
      // never throws; race 90s, timeout = ws-down reconnect.
      return await Promise.race([fn(), sleepMs(90_000).then(() => { throw new Error(`websocket timeout on ${label} after 90000ms`); })]);
    } catch (e) {
      last = e;
      const msg = e?.message || e;
      if ((!is429(msg) && !isWsDown(msg)) || i === tries - 1) throw e;
      const wait = [2000, 5000, 10000, 20000, 30000, 30000, 30000][i] || 30000;
      console.error(`rpc ${isWsDown(msg) ? 'ws-down' : '429'} on ${label}: backoff ${wait}ms (try ${i + 1}/${tries})`);
      await sleepMs(wait);
      if (isWsDown(msg) && rpcReconnectHook) { try { await rpcReconnectHook(label); } catch (re) { console.error(`rpc reconnect hook failed on ${label}: ${re?.message || re}`); } }
    }
  }
  throw last;
}

const indexerUrl = env.FLOP_INDEXER_URL || 'https://mailbox.testnet.flop.network';
const optionsPreview = {
  miner, model, endpoint, via, rpc, indexerUrl,
  maxFlop: env.MAX_FLOP, maxFlopRaw: maxFlopRaw.toString(),
  maxTokens, maxDurationSeconds,
  maxFeeMultiplierRaw: (sdkMaxMult * SCALE).toString(),
  maxFeeMultiplier: `${sdkMaxMult}x`,
  openTipFlop: OPEN_TIP_FLOP, openTipRaw: OPEN_TIP_RAW.toString(), openEraBlocks: OPEN_ERA_BLOCKS,
  feeEstimateIncludesTip: feeEstimate,
  promptChars: prompt.length,
};
if (DRY) {
  console.log(JSON.stringify({ dry_run: true, session_options: optionsPreview }, null, 2));
  process.exit(0);
}

// ---- live path: identical construction to CLI 0.13.0 session run ----
const keystorePath = env.KEYSTORE || '';
if (!keystorePath || !fs.existsSync(keystorePath)) fail(`keystore not found at ${keystorePath}`);
const password = env.FLOP_SESSION_PW;
if (!password) fail('keystore password environment variable is unset: FLOP_SESSION_PW');

const nm = env.FLOP_CLI_NODE_MODULES || path.join(BASE, 'cli', 'node_modules');
let sdk, Keyring, cryptoWaitReady, readMinerCapacityState, minerCapacity;
try {
  sdk = await import(path.join(nm, '@flop-labs', 'sdk', 'dist', 'index.js'));
  ({ readMinerCapacityState, minerCapacity } = await import(path.join(nm, '@flop-labs', 'sdk', 'dist', 'compute-channel', 'capacity-reservation.js'))); // #122/#123
  ({ Keyring } = await import(path.join(nm, '@polkadot', 'keyring', 'index.js')));
  ({ cryptoWaitReady } = await import(path.join(nm, '@polkadot', 'util-crypto', 'index.js')));
} catch (e) {
  fail(`SDK import failed from ${nm}: ${e.message}`);
}
if (typeof sdk.runDirectSession !== 'function') fail('SDK runDirectSession not exported (need @flop-labs/sdk 0.20.0)');
if (typeof readMinerCapacityState !== 'function' || typeof minerCapacity !== 'function') fail('RUNTIME_INCOMPATIBLE: SDK capacity-reservation exports missing (need 0.20.0)', 75);
// Runtime 1014062 (live by 31 Dec) is only admitted by CLI 0.15.1 /
// SDK 0.20.0 exact (#144, supersedes #141 0.19.0 pin); older/newer SDK refused. Pin-check pre-open
// (exit 75, proven no tx) instead of discovering mid-session.
try {
  const sdkVer = JSON.parse(fs.readFileSync(path.join(nm, '@flop-labs', 'sdk', 'package.json'), 'utf8')).version;
  if (sdkVer !== '0.20.0') fail(`RUNTIME_INCOMPATIBLE: @flop-labs/sdk ${sdkVer} != 0.20.0 (exact pin #144, runtime 1014062)`, 75);
} catch (e) {
  if (String(e.message).includes('RUNTIME_INCOMPATIBLE')) throw e;
  fail(`RUNTIME_INCOMPATIBLE: cannot read SDK version (${e.message})`, 75);
}
try { process.env[sdk.RPC_TIMEOUT_ENV] = '60000'; } catch { /* CLI --rpc-timeout parity, best effort */ }

await cryptoWaitReady();
let pair;
try {
  const json = JSON.parse(fs.readFileSync(keystorePath, 'utf8'));
  const keyring = new Keyring({ type: json.encoding?.content?.[1] ?? 'sr25519', ss58Format: 42 });
  pair = keyring.addFromJson(json);
  pair.decodePkcs8(password);
} catch {
  fail('invalid Polkadot keystore or incorrect password');
}
if (env.AGENT && pair.address !== env.AGENT) {
  fail(`keystore address ${pair.address} does not match AGENT ${env.AGENT} — refusing`);
}

let client;
try {
  const profile = sdk.getFlopNetworkProfile('testnet');
  // RPC connect retry with backoff (17 Dec): transient WS stalls
  // retry 2s/5s; genesis/runtime incompatibility fails fast
  // (retrying cannot fix a wrong chain or old SDK), exit 75 =
  // proven pre-open, daemon refunds the attempt. Text turn can run
  // 255s in SDK 0.19.0 — outer wrapper timeout stays 1800s (>=300s).
  const fatal = /genesis|runtime.*incompat|incompat.*runtime|spec.?version/i;
  let lastErr;
  for (const rpcTry of rpcList(rpc)) {
    if (client) break;
    for (let attempt = 0; attempt < 2 && !client; attempt++) {
      try {
        client = await sdk.FlopClient.createWithKeypair(rpcTry, pair, { expectedGenesisHash: profile.expectedGenesisHash });
        if (rpcTry !== rpc) console.error(`rpc failover: connected via ${rpcHost(rpcTry)}`);
      } catch (e) {
        lastErr = e;
        const msg = e instanceof Error ? e.message : String(e);
        if (fatal.test(msg)) fail(`${/genesis/i.test(msg) ? 'GENESIS_MISMATCH' : 'RUNTIME_INCOMPATIBLE'}: ${msg}`, 75);
        console.error(`rpc connect failed host=${rpcHost(rpcTry)} ${is429(msg) ? '429' : ''} attempt=${attempt + 1}`);
        if (attempt < 1) await sleepMs(is429(msg) ? 5000 : 2000);
      }
    }
  }
  if (!client) fail(`RPC_429 rpc connect failed after failover (pre-open): ${lastErr?.message || lastErr}`, 75);

  // Fail-closed chain multiplier precheck (exit 75 = proven pre-open).
  let multRaw;
  try {
    const q = client.api?.query?.transactionPayment?.nextFeeMultiplier;
    if (typeof q !== 'function') throw new Error('nextFeeMultiplier query unavailable');
    multRaw = BigInt(String(await retry429(() => q(), 'nextFeeMultiplier')));
  } catch (e) {
    fail(`RPC_FAILED fee multiplier unreadable (${e.message}) — refusing pre-open, exceeds ceiling check cannot pass`, 75);
  }
  if (multRaw > sdkMaxMult * SCALE) {
    const shown = Number(multRaw) / 1e18;
    fail(`direct session open refused: chain fee multiplier ${shown.toFixed(2)}x exceeds ceiling ${sdkMaxMult}x`, 75);
  }
  // #141 live total (fee+0.1 tip) vs unchanged fee_max, parity
  // with multi bridge liveFee guard (+0.02 quote slack).
  const liveFee = 0.0118 * (Number(multRaw) / 1e18) + OPEN_TIP_FLOP;
  if (liveFee > feeMax + 0.02 || (!tariffExempt && liveFee > 0.5 * escrowFlop + 0.02)) {
    fail(`fee ceiling: live fee+tip ~${liveFee.toFixed(4)} exceeds fee_max ${feeMax} or 50% of escrow ${escrowFlop} — refusing pre-open`, 75);
  }
  console.error(`sdk bridge: chain fee multiplier ${(Number(multRaw) / 1e18).toFixed(2)}x within ${sdkMaxMult}x ceiling; opening via=${via} escrow=${env.MAX_FLOP}`);
  // #123 live capacity pre-open gate (parity with multi #122):
  // MinerCapacityFullyReserved burned fee+escrow when reservations
  // filled between daemon scan and open. SDK read at finalized
  // head, fail pre-open exit 75 (attempt refunded, zero burn).
  // SDK 0.19.0 runDirectSession internal routing verified in
  // dist/compute-channel/direct-session.js: /session/info is
  // routed by opened.enclaveKey (rt.info(channelId, key,
  // opened.enclaveKey)) and enclave/miner/model are verified —
  // no info-routing fix needed on the single path.
  try {
    const capState = await retry429(() => readMinerCapacityState(client.api, miner), 'capacityState');
    // #124 fail-closed on missing capacity state (parity multi).
    if (!capState) fail('capacity pre-open: capacity state missing; refusing, no channel submitted', 75);
    const capFit = minerCapacity(capState);
    console.error(`sdk bridge: capacity123 cap=${capFit.cap} reserved=${capFit.reserved} rate=${capFit.rate} fits=${capFit.fits}${capFit.reason ? ' reason=' + capFit.reason : ''}`);
    if (!capFit.fits) fail(`capacity pre-open: miner capacity ${capFit.reason || 'does not fit'} cap=${capFit.cap} reserved=${capFit.reserved} rate=${capFit.rate}; no channel submitted`, 75);
  } catch (e) {
    if (String(e.message).includes('capacity pre-open')) throw e;
    fail(`capacity pre-open: capacity state unreadable (${String(e?.message || e).slice(0, 160)}); refusing, no channel submitted`, 75);
  }

  const result = await sdk.runDirectSession({
    api: tippedOpenApi(client.api), // #141 tip 0.1 + era 32, open methods only
    signer: client.signer,
    miner,
    model,
    prompt,
    maxFlop: maxFlopRaw,
    maxTokens,
    maxDurationSeconds,
    via,
    endpoint,
    headers: {},
    indexerUrl,
    maxFeeMultiplierRaw: sdkMaxMult * SCALE, // per-agent cap <=110x #118; 0n (disable) is never used
  });
  // Same JSON shape the CLI --json prints (wrapper/daemon parity).
  console.log(JSON.stringify({
    reply: result.reply,
    miner: result.miner,
    channel: `0x${Buffer.from(result.channelId).toString('hex')}`,
    settle_tx: result.settleTx,
    cooperative: 'cooperative' in result.settlement && result.settlement.cooperative,
    verified_turns: result.receipts.length,
    finish_reason: result.receipts[0]?.finishReason,
    completion_tokens: result.receipts[0]?.completionTokens?.toString(),
    open_mode: 'sdk',
    open_tip_flop: OPEN_TIP_FLOP, open_era_blocks: OPEN_ERA_BLOCKS,
    max_fee_multiplier: `${sdkMaxMult}x`,
  }));
} catch (error) {
  // #124 finalized dispatch failure (code contract; SDK error
  // .name is plain 'Error'): no channel opened, escrow not
  // locked — report empty channel + dispatch_failed prefix.
  const dispatchFailed = error?.code === 'TRANSACTION_FINALIZED_FAILED' || error?.outcome === 'finalized_failed';
  const channelId = !dispatchFailed && error && typeof error === 'object' && 'channelId' in error && error.channelId instanceof Uint8Array
    ? `0x${Buffer.from(error.channelId).toString('hex')}` : null;
  let diagnostics;
  try { diagnostics = sdk.getDirectSessionDiagnostics?.(error); } catch { /* optional */ }
  const rawMessage = error instanceof Error ? error.message : String(error);
  const message = dispatchFailed ? `dispatch_failed ${rawMessage}; no channel opened, escrow not locked` : rawMessage;
  console.log(JSON.stringify({
    code: 'SESSION_FAILED',
    message,
    ...(diagnostics ? { diagnostics } : {}),
    channel: channelId,
    verified_turns: null,
    cooperative: null,
    recovery: channelId ? 'inspect finalized channel and terminal events before retrying' : 'no channel reported',
  }));
  console.error(message);
  // SDK ceiling assert during discovery: proven pre-open, refundable.
  process.exit(!channelId && /exceeds ceiling|rpc_429|rpc_failed|429|no live signed offer|no live offer/i.test(message) ? 75 : 1);
} finally {
  try { await client?.disconnect(); } catch { /* shutdown best effort */ }
}
