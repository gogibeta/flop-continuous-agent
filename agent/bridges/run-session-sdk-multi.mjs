#!/usr/bin/env node
// run-session-sdk-multi.mjs — multi-turn SDK-direct session,
// DEFAULT for every agent (user order 17 Dec 2026). Funded
// regime-B long 17-30 canary ladder (17@24k -> 24@32k ->
// 30@32-36k history, 14B primary/32B opportunistic, offer
// duration3600/maxTurns>=64/minEscrow<=1.6, escrow 1.6 funded
// /1.0 low); friends/low scaled short multi
// under CLI guards (daemon/wrapper pass escrow<=2.5, fee<=1.0,
// SDK_MAX_MULT=48, FUNDED_SDK=0 — bridge grants no funded caps).
//
// Why a separate bridge: @flop-labs/sdk 0.19.0 runDirectSession
// (and the CLI) run exactly ONE chat turn. The protocol itself
// is multi-turn native: signed offers grant maxTurns (98/100
// live offers grant 1024), ChannelSession.chatTurn() verifies +
// acks each turn, aggregateGn() sums verified turns, and
// cooperative close co-signs the cumulative root/Gn. This bridge
// replicates runDirectSession's signed-offer open / identity /
// info checks / cooperative-close-with-force-fallback exactly
// (deep imports from the pinned SDK dist, fail-closed if the
// surface moves), then loops chatTurn for TURNS=2..3 with full
// message history each turn.
//
// Safety (no-loss / recovery):
//  - Signed-offer only, offer.maxTurns >= TURNS required;
//    force-open is maxTurns=1 in the SDK and is refused here.
//  - Per-turn tariff guard in preAcceptReceipt (before ack):
//    forceSettlePayable(basePerTurn, verified+1, cumulative Gn,
//    pricePerGn) <= escrow, AND long mode cumulativeGn*2e-8*
//    1.025 <= escrow (regime-B voucher value +2.5%), else that
//    turn is refused unacked and the verified prefix settles.
//  - Long latency abort: average turn latency >100s after
//    >=3 verified turns stops follow-ups, settles prefix
//    (30 turns must fit the 3600s channel with close buffer).
//  - Deadline-aware stop: a follow-up turn starts only if
//    >525s (255s max text turn + 270s close/DA buffer) remain
//    in the channel lifetime; otherwise settle the prefix.
//  - Any turn error after >=1 verified turn settles the prefix
//    (cooperative, force fallback) instead of stranding escrow;
//    zero verified turns follow the SDK refund path.
//  - One attempt per channel: the daemon counts one attempt for
//    the whole session; this bridge never reopens/retries a turn.
//  - Guards unchanged: escrow <= passed cap (<=27 funded only,
//    <=2.5 friends/low), fee <= passed cap (<=1.38 funded #118,
//    <=1.0 friends/low), fee <=50% escrow, mult <=SDK_MAX_MULT
//    (<=110x funded #118, 48x friends/low; daemon refuses >=49x; >110 pre-open exit, zero burn)
//    re-read fail-closed pre-open (exit 75 = proven no tx),
//    max_tokens 1536/turn, duration 600-1200s.
//
// Env: same contract as run-session-sdk.mjs plus TURNS (2|3)
// and PROMPTS_JSON (JSON array of TURNS prompt strings, env
// only, never argv/logged). PROMPT = first prompt (compat).
// Output: identical JSON shape to the single-turn bridge plus
// verified_turns / aggregate_gn / per_turn_gn / turns_requested
// / stopped_reason / prompt_sources. Dry run: --dry-run prints
// options (prompt lengths only) and exits 0, nothing spent/read.
//
// Research prompt generator (17 Dec 2026): only when PROMPT_GEN=1
// AND HMS_API_KEY is present, prompt-gen.mjs writes the initial
// prompt pre-open (total cap ~100s, from PROMPT_TOPIC) and each
// follow-up from the miner's last reply (only if >525s+75s of
// channel life remain, 30s/attempt, 75s total). The API is a free
// upstream that has timed out >90s under saturation, so every
// generation is capped-timeout + pool fallback: on any failure
// the static PROMPTS_JSON prompt is used and the channel is
// never blocked/stranded waiting on it. Key/prompt text are
// never logged; stderr carries source/attempts/latency only.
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
let TURN_BUDGET_MS = 900_000; // set below: evidence close buffer (miner DA+TOPLOC+settle)

function fail(msg, code = 75) { // validation/pre-open default: proven no tx, attempt refunded
  console.log(JSON.stringify({ code: 'SESSION_FAILED', message: msg, channel: null, recovery: 'no channel reported' }));
  console.error(msg);
  process.exit(code);
}

const miner = env.MINER || '';
const model = env.MODEL || '';
const endpoint = env.ENDPOINT || '';
const via = env.VIA || 'offer';
const rpc = env.RPC || 'wss://flop-testnet-rpc.publicnode.com';
const maxDurationSeconds = Number(env.MAX_DURATION || '1200');
const maxTokens = Number(env.MAX_TOKENS || '1536');
const feeEstimate = Number(env.FEE_ESTIMATE || '0.15'); // #141 total fee+tip; daemon passes live total, default = 0.05 floor + 0.1 tip
const feeMax = Number(env.FEE_MAX_FLOP || env.FEE_MAX || '1.0');
const escrowCap = Number(env.ESCROW_CAP_FLOP || '2.5');
const turns = Number(env.TURNS || '0');
let prompts = [];
try { prompts = JSON.parse(env.PROMPTS_FILE ? fs.readFileSync(env.PROMPTS_FILE, 'utf8') : (env.PROMPTS_JSON || '[]')); } catch { fail('PROMPTS_FILE/PROMPTS_JSON must hold a JSON array of prompt strings'); }
let sdkMaxMult = HARD_MAX_MULT;
if (env.SDK_MAX_MULT) {
  const n = Number(env.SDK_MAX_MULT);
  if (!Number.isFinite(n) || n <= 0 || n > 110) fail(`SDK_MAX_MULT must be in (0,110], got ${env.SDK_MAX_MULT}`);
  sdkMaxMult = BigInt(Math.floor(n));
}
if (!miner || !model || !endpoint) fail('MINER, MODEL and ENDPOINT are required');
if (!endpoint.startsWith('https://')) fail(`ENDPOINT must be an https origin, got: ${endpoint}`);
const isBare = via === 'bare';
if (via !== 'offer' && !isBare) fail(`multi-turn VIA must be offer or bare, got: ${via}`);
// Bare-open (#115, user-authorized canary 20 Dec): caller-set
// maxTurns/maxDuration via pallet openChannel, no signed-offer
// terms (minEscrow/maxDuration/expiry do not bind). Escrow floor
// is on-chain: reservationRate x duration x
// unconsentedReservationTariff (41335978835 raw live 20 Dec,
// maxUnconsentedSessionBlocks 14400) — escrow 0.5 therefore caps
// settleable allowance at ~12.1M Gn (~0.24 voucher); sizing must
// fund floor x1.02+, verified live pre-open below, hard cap
// BARE_ESCROW_CAP (default 1.5) and balance floor. Enclave key is
// pinned from a fresh POST /session/offer or a live listed offer;
// identity/info/ack/checkpoint/coop-close path is identical.
if (!(Number.isInteger(turns) && turns >= 2 && turns <= 128)) fail(`TURNS must be 2..128 for the multi bridge (auto ladder 8..48, no 9-16 gap), got ${env.TURNS}`);
// Long shape = turns>=17 OR duration>1200: auto rung0/1 run
// 8/12 turns on 2400/3600s channels (the canary-truncation
// fix) and need the 900s evidence close reserve, not 700s.
const isLong = turns >= 17 || maxDurationSeconds > 1200;
TURN_BUDGET_MS = isLong ? 900_000 : 700_000; // close buffer only; turn projection added separately
// Bare short-duration (#115 canary01): fixed 900s reserve is half
// an 1800s channel and truncates settleable ceiling below target;
// scale reserve to duration/4 clamped 300-900s (evidence took
// ~7m after close on canary2, allowance maturity is the binding
// wait, not evidence, at high reservation rates).
if (via === 'bare') TURN_BUDGET_MS = Math.min(900, Math.max(300, Math.floor(maxDurationSeconds / 4))) * 1000;
// #117 settle margin max(380, 30% duration) blocks (~secs) for
// the full-context shape: evidence/DA/TOPLOC must land inside
// the channel. 1800s->540, 1200s->380, 3600s->1080 (was flat
// 900 long / duration/4 bare). Legacy shapes unchanged.
const settleMarginBlocks = Math.max(380, Math.ceil(maxDurationSeconds * 0.30));
if (env.CONTEXT_RESET === '1') TURN_BUDGET_MS = settleMarginBlocks * 1000;
const targetGn = Number(env.TARGET_GN || '0');
// #116 close-early A/B: initiate cooperative close at turn-end
// so miner DA/TOPLOC retirement overlaps the cap-allowance
// wait instead of starting after it (~7m evidence, proven
// canary). Same claim, same evidence gate; if the miner
// rejects/queues, allowance wait + evidence poll + force
// fallback below are unchanged. Daemon alternates by attempt.
const closeEarly = env.CLOSE_EARLY === '1';
let closeEarlyOutcome = null; // settled|rejected|pending|off
let settleWaitMs = null;
if (!(Number.isFinite(targetGn) && targetGn >= 0)) fail(`TARGET_GN must be a non-negative Gn target, got ${env.TARGET_GN}`);
const expectedHistory = /32b/i.test(model)
  ? (turns >= 30 ? 24000 : turns >= 17 ? 16000 : 12000)
  : (turns >= 30 ? 36000 : turns >= 24 ? 32000 : turns >= 17 ? 24000 : 16000);
const historyTokens = Number(env.HISTORY_TOKENS || expectedHistory);
if (![12000,16000,24000,32000,36000,40000].includes(historyTokens)) fail(`HISTORY_TOKENS must be a context band 12000/16000/24000/32000/36000/40000, got ${env.HISTORY_TOKENS}`);
if (!Array.isArray(prompts) || prompts.length !== turns || prompts.some((p) => typeof p !== 'string' || !p.trim())) {
  fail(`PROMPTS_JSON must hold exactly ${turns} non-empty prompt strings`);
}
if (env.CONTEXT_RESET !== '1' && env.PROMPT && env.PROMPT !== prompts[0]) fail('PROMPT must equal PROMPTS_JSON[0]'); // full-context prompt travels via PROMPTS_FILE only (env size limit)
const contextReset = env.CONTEXT_RESET === '1';
if (contextReset) {
  // #117 A/B: 8 vs 256 on the same genuine 39.8k dossier.
  if (![8,256,512].includes(maxTokens)) fail(`full-context MAX_TOKENS must be 8/256/512, got ${maxTokens}`);
  if (historyTokens !== 40000) fail('full-context HISTORY_TOKENS must be 40000');
} else if (!(maxTokens >= 1024 && maxTokens <= 1536)) fail(`MAX_TOKENS must be 1024-1536 per turn (hard guard), got ${maxTokens}`);
// Long channel (turns>=17 or duration>1200) is 2400-3600s;
// short multi stays 600-1200s.
if (isBare) {
  // #117 duration tier 900-1800 (margin 380-540 inside).
  if (!(maxDurationSeconds >= 900 && maxDurationSeconds <= 10800)) fail(`bare MAX_DURATION must be 900-10800 (chain maxUnconsented 14400), got ${maxDurationSeconds}`);
} else if (contextReset) {
  if (!(maxDurationSeconds >= 900 && maxDurationSeconds <= 3600)) fail(`full-context MAX_DURATION must be 900-3600, got ${maxDurationSeconds}`);
} else if (isLong) {
  if (!(maxDurationSeconds >= 2400 && maxDurationSeconds <= 3600)) fail(`long multi-turn MAX_DURATION must be 2400-3600, got ${maxDurationSeconds}`);
} else if (!(maxDurationSeconds >= 600 && maxDurationSeconds <= 1200)) fail(`MAX_DURATION must be 600-1200, got ${maxDurationSeconds}`);
if (!(feeEstimate > 0 && feeEstimate <= feeMax && feeMax <= 1.38)) fail(`fee estimate ${feeEstimate} outside (0, ${feeMax}] with fee_max <= 1.38 hard guard`);

function parseFlopRaw(s, name) {
  const m = /^(\d+)(?:\.(\d{1,18}))?$/.exec(String(s).trim());
  if (!m) fail(`${name} must be a decimal FLOP amount, got ${JSON.stringify(s)}`);
  return BigInt(m[1]) * SCALE + BigInt((m[2] || '').padEnd(18, '0'));
}
const maxFlopRaw = parseFlopRaw(env.MAX_FLOP || '', 'MAX_FLOP');
const escrowFlop = Number(env.MAX_FLOP);
if (!(escrowFlop >= 0.5 && escrowFlop <= escrowCap && escrowCap <= 27.0)) {
  fail(`escrow ${env.MAX_FLOP} outside 0.5-${escrowCap} (cap <=27 funded / <=2.5 friends, wrapper-enforced)`);
}
// Tariff-escrow exemption (#99, user-approved 19 Dec): full-context
// shape escrow is tariff-sized, fee ratio does not apply when
// escrow >= max(0.5, targetGn*2e-8*1.1). Rust enforces live_min.
const tariffExempt = isBare || (contextReset && escrowFlop >= Math.max(0.5, targetGn * 2e-8 * 1.1)) || (!contextReset && turns >= 2 && escrowFlop >= 0.5 && escrowFlop <= 1.0); // #101 retained tariff-sized
if (!tariffExempt && feeEstimate > 0.5 * escrowFlop) fail(`fee estimate ${feeEstimate} exceeds 50% of escrow ${escrowFlop} (ratio guard)`);
// #146 funded signed high-min esc<=27 (daemon-bounded);
// friends/low unchanged 2.5.
const longEscCap = env.FUNDED_SDK === '1' ? 27 : 2.5;
if (turns >= 17 && !(escrowFlop >= 1.0 && escrowFlop <= longEscCap)) {
  fail(`long multi-turn (turns>=17) escrow must be 1.0-${longEscCap}, got ${env.MAX_FLOP}`);
}
if (isLong && escrowFlop > longEscCap) {
  fail(`long multi-turn escrow cap ${longEscCap}, got ${env.MAX_FLOP}`);
}


// RPC 429 failover (17 Dec live: GetBlock RPS 429 killed 8/11
// Unknown incl. recovery): rotate through RPC + FLOP_RPC_URLS
// pool (env-only, host-only logging) with backoff; 429 is
// pre-open/refundable only when no channel was submitted.
const is429 = (m) => /429|rps limit|too many connections|rate.?limit/i.test(String(m || ''));
const rpcHost = (u) => { try { return new URL(u).host; } catch { return 'rpc'; } };
function rpcList(primary) {
  const pool = String(env.FLOP_RPC_URLS || '').split(',').map((x) => x.trim()).filter(Boolean);
  const all = [...new Set([primary, ...pool, 'wss://flop-testnet-rpc.publicnode.com', 'wss://testnet.flop.network'].filter(Boolean))];
  // GetBlock RPS 429 kills SDK-internal queries mid-open (live
  // 17 Dec); latency gap vs PublicNode is ~15ms, prefer stable.
  const rank = (u) => /publicnode/.test(u) ? 0 : /dwellir/.test(u) ? 1 : /getblock/.test(u) ? 3 : 2;
  const sorted = all.sort((a, b) => rank(a) - rank(b));
  // Parallel siblings must not herd one RPC primary (#96):
  // rotate among the stable three by attempt id; GetBlock
  // (RPS-429-prone) stays last.
  const stable = sorted.filter((u) => !/getblock/.test(u));
  const rest = sorted.filter((u) => /getblock/.test(u));
  if (stable.length > 1) {
    const seed = String(env.SESSION_ATTEMPT_ID || miner);
    let h = 0; for (const c of seed) h = (h * 31 + c.charCodeAt(0)) >>> 0;
    const k = h % Math.min(3, stable.length);
    return [...stable.slice(k), ...stable.slice(0, k), ...rest];
  }
  return sorted;
}
const sleepMs = (ms) => new Promise((r) => setTimeout(r, ms));
// WS drop mid-session (live 20 Dec rung4: official RPC 1006
// abnormal closure during 16 turns, settle snapshot/close then
// failed instantly "WebSocket is not connected" chain_
// getFinalizedHead, +0.425 voucher lost): retry429 only retried
// 429, single pre-open client, recovery reused dead socket.
// Now WS-down errors retry with backoff + reconnect hook that
// rotates RPC pool and rebuilds client/runtime (#104).
const isWsDown = (m) => /websocket is not connected|websocket.*(closed|disconnect)|abnormal closure|1006|connection (closed|reset|terminated)|socket hang up|econnreset|epipe/i.test(String(m || ''));
let rpcReconnectHook = null;
async function retry429(fn, label, tries = 8) {
  let last;
  for (let i = 0; i < tries; i++) {
    try {
      // #113 hang guard: a dead-but-open socket never throws, so
      // retry429 never fired and the settle window burned in a
      // silent close/snapshot hang (agent-06 8/8 loss 20 Dec,
      // evidence poll never ran). Race every call; timeout is
      // classified ws-down -> reconnect + retry, except close
      // where a timed-out submit may have landed: throw to the
      // evidence poll instead of resubmitting blind.
      const timeoutMs = label === 'close' ? 120_000 : 90_000;
      return await Promise.race([
        fn(),
        sleepMs(timeoutMs).then(() => { throw new Error(`websocket timeout on ${label} after ${timeoutMs}ms`); }),
      ]);
    } catch (e) {
      last = e;
      const msg = e?.message || e;
      if (label === 'close' && /websocket timeout/.test(String(msg))) throw e;
      if ((!is429(msg) && !isWsDown(msg)) || i === tries - 1) throw e;
      const wait = ([2000, 5000, 10000, 20000, 30000, 30000, 30000][i] || 30000) + Math.floor(Math.random() * 1500);
      console.error(`rpc ${isWsDown(msg) ? 'ws-down' : '429'} on ${label}: backoff ${wait}ms (try ${i + 1}/${tries})`);
      await sleepMs(wait);
      if (isWsDown(msg) && rpcReconnectHook) {
        try { await rpcReconnectHook(label); } catch (re) { console.error(`rpc reconnect hook failed on ${label}: ${re?.message || re}`); }
      }
    }
  }
  throw last;
}

const indexerUrl = env.FLOP_INDEXER_URL || 'https://mailbox.testnet.flop.network';
// Prompt generator gate: explicit PROMPT_GEN=1 plus a usable key.
// Placeholder/absent key = pool prompts, exactly as before.
const promptGenRequested = env.PROMPT_GEN === '1';
const promptGenKeyPresent = (!!env.HMS_API_KEY && !/^PLACE_YOUR/i.test(env.HMS_API_KEY.trim())) || (!!env.BITLLM_BASE_URL && !/PLACE_YOUR/i.test(env.BITLLM_BASE_URL));
const promptGenEnabled = env.CONTEXT_RESET !== '1' && promptGenRequested && promptGenKeyPresent;
const promptTopic = env.PROMPT_TOPIC || '';
const promptSources = prompts.map(() => 'fallback');
const promptGenReasons = prompts.map(() => null);
let outerReceipts = []; let outerTurnLatenciesMs = []; let outerSession = null; let outerStopped = null; let outerAcked = null; let outerEvidenceStatus = null; const bridgeStartedMs = Date.now();
let outerAdaptiveTargetGn = null; let outerCharsPerToken = null; let outerPrecisionTurn = null; let outerPacedMs = 0;
async function maybeGeneratePrompt(kind, fallback, timeoutMs, totalTimeoutMs, priorReply = '') {
  // Dynamic import: a partial deploy without prompt-gen.mjs must
  // degrade to pool prompts, never break the bridge.
  try {
    const { generateResearchPrompt } = await import('./prompt-gen.mjs');
    return await generateResearchPrompt({
      kind, topic: promptTopic, priorReply, fallback, env, timeoutMs, totalTimeoutMs,
    });
  } catch {
    return { prompt: fallback, source: 'fallback', attempts: 0, latencyMs: 0, reason: 'import_failed' };
  }
}
if (DRY) {
  console.log(JSON.stringify({
    dry_run: true,
    session_options: {
      miner, model, endpoint, via, rpc, indexerUrl,
      maxFlop: env.MAX_FLOP, maxFlopRaw: maxFlopRaw.toString(),
      maxTokens, maxDurationSeconds, turns, historyTokens, long: isLong,
      targetGn, closeReserveSecs: TURN_BUDGET_MS / 1000,
      wrapperTimeoutSecs: Number(env.WRAPPER_TIMEOUT_SECS || 0) || null,
      promptChars: prompts.map((p) => p.length),
      maxFeeMultiplierRaw: (sdkMaxMult * SCALE).toString(),
      maxFeeMultiplier: `${sdkMaxMult}x`,
      openTipFlop: OPEN_TIP_FLOP, openTipRaw: OPEN_TIP_RAW.toString(), openEraBlocks: OPEN_ERA_BLOCKS,
      feeEstimateIncludesTip: feeEstimate,
      minOfferMaxTurns: turns,
      promptGen: {
        enabled: promptGenRequested,
        keyPresent: promptGenKeyPresent,
        effective: promptGenEnabled,
        topic: promptTopic || null,
      },
    },
  }, null, 2));
  process.exit(0);
}

const keystorePath = env.KEYSTORE || '';
if (!keystorePath || !fs.existsSync(keystorePath)) fail(`keystore not found at ${keystorePath}`);
const password = env.FLOP_SESSION_PW;
if (!password) fail('keystore password environment variable is unset: FLOP_SESSION_PW');

// Initial research prompt, generated pre-open (before any chain
// connection, so a slow API holds no socket and the signed offer
// is still fetched fresh afterwards). Total cap ~100s across
// retries; any failure keeps the pool prompt. Replace only on
// api success.
if (promptGenEnabled) {
  const gen = await maybeGeneratePrompt('initial', prompts[0], 20_000, 60_000);
  promptSources[0] = gen.source; promptGenReasons[0] = gen.reason || null;
  if (gen.source !== 'fallback') prompts[0] = gen.prompt;
  console.error(`sdk multi bridge: prompt-gen kind=initial source=${gen.source} attempts=${gen.attempts} latency_ms=${gen.latencyMs}`);
}

const nm = env.FLOP_CLI_NODE_MODULES || path.join(BASE, 'cli', 'node_modules');
const cc = (...p) => path.join(nm, '@flop-labs', 'sdk', 'dist', 'compute-channel', ...p);
let sdk, Keyring, cryptoWaitReady, decodeAddress, randomAsU8a, u8aToHex;
let createDirectSessionRuntime, ChannelSession, signOfferAcceptance, offerFromRow, cappedOfferText;
let fetchSessionInfoProof, verifySessionInfoProof, modelIdentityHash;
let readMinerCapacityState, minerCapacity;
let STRUCTURED, encodeChatTurnEnvelope, u8aEq, decodeTextTurnOutput;
let channelIdV1, forceSettlePayable, renderDirectChat, SessionKey, ready, buildVerifiedTurns, TranscriptBlob;
try {
  const sdkVer = JSON.parse(fs.readFileSync(path.join(nm, '@flop-labs', 'sdk', 'package.json'), 'utf8')).version;
  if (sdkVer !== '0.20.0') fail(`RUNTIME_INCOMPATIBLE: @flop-labs/sdk ${sdkVer} != 0.20.0 (exact pin #144, runtime 1014062)`, 75);
  sdk = await import(path.join(nm, '@flop-labs', 'sdk', 'dist', 'index.js'));
  ({ Keyring } = await import(path.join(nm, '@polkadot', 'keyring', 'index.js')));
  ({ cryptoWaitReady, decodeAddress, randomAsU8a } = await import(path.join(nm, '@polkadot', 'util-crypto', 'index.js')));
  ({ u8aToHex } = await import(path.join(nm, '@polkadot', 'util', 'index.js')));
  ({ createDirectSessionRuntime } = await import(cc('direct-session-chain.js')));
  ({ ChannelSession } = await import(cc('session.js')));
  ({ signOfferAcceptance } = await import(cc('offers.js')));
  ({ offerFromRow, cappedOfferText } = await import(cc('offer-row.js'))); // #111 POST /session/offer
  ({ STRUCTURED_CHAT_TURN_VERSION: STRUCTURED, encodeChatTurnEnvelope, u8aEq } = await import(cc('protocol.js')));
  ({ decodeTextTurnOutput } = await import(cc('transport-http.js')));
  ({ channelIdV1, forceSettlePayable } = await import(cc('transcript.js')));
  ({ renderDirectChat } = await import(cc('direct-chat.js')));
  ({ SessionKey, ready } = await import(cc('crypto.js')));
  ({ buildVerifiedTurns } = await import(cc('dispute.js')));
  ({ TranscriptBlob } = await import(cc('da.js')));
  ({ fetchSessionInfoProof, verifySessionInfoProof, modelIdentityHash } = await import(path.join(nm, '@flop-labs', 'sdk', 'dist', 'miner-admission.js')));
  ({ readMinerCapacityState, minerCapacity } = await import(cc('capacity-reservation.js'))); // #122
} catch (e) {
  if (String(e.message).includes('RUNTIME_INCOMPATIBLE')) throw e;
  fail(`RUNTIME_INCOMPATIBLE: multi-turn SDK deep import failed from ${nm}: ${e.message}`, 75);
}
// Fail closed pre-open if the pinned SDK surface moved.
for (const [name, fn] of Object.entries({
  createDirectSessionRuntime, ChannelSession, signOfferAcceptance, offerFromRow, cappedOfferText,
  encodeChatTurnEnvelope, u8aEq, decodeTextTurnOutput, channelIdV1, fetchSessionInfoProof, verifySessionInfoProof, modelIdentityHash,
  forceSettlePayable, renderDirectChat, SessionKey, ready, buildVerifiedTurns, TranscriptBlob,
  readMinerCapacityState, minerCapacity,
})) {
  if (typeof fn !== 'function') fail(`RUNTIME_INCOMPATIBLE: SDK deep export ${name} missing (need 0.20.0)`, 75);
}
try { process.env[sdk.RPC_TIMEOUT_ENV] = '60000'; } catch { /* best effort */ }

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

// #131 enclaveKey must be 32 bytes non-zero pre-open (empty
// Uint8Array is truthy and previously locked escrow first).
const validEnclaveKey = (k) => {
  try {
    const b = k instanceof Uint8Array ? k : (Array.isArray(k) ? Uint8Array.from(k) : null);
    return !!b && b.length === 32 && b.some((x) => x !== 0);
  } catch { return false; }
};
// #141 SDK 0.19.0 info() sessionRouteKey throws TypeError
// unless enclaveKey is a real 32-byte Uint8Array (Array /
// hex / undefined fail pre-request). Normalize before any
// info() call; validEnclaveKey above already gated shape.
const asEnclaveKey = (k) => (k instanceof Uint8Array ? k : Uint8Array.from(k));
const sameAccount = (a, b) => u8aEq(
  typeof a === 'string' ? decodeAddress(a) : a,
  typeof b === 'string' ? decodeAddress(b) : b,
);

let client;
let channelId = null;
try {
  const profile = sdk.getFlopNetworkProfile('testnet');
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

  let multRaw;
  try {
    const q = client.api?.query?.transactionPayment?.nextFeeMultiplier;
    if (typeof q !== 'function') throw new Error('nextFeeMultiplier query unavailable');
    multRaw = BigInt(String(await retry429(() => q(), 'nextFeeMultiplier')));
  } catch (e) {
    fail(`RPC_FAILED fee multiplier unreadable (${e.message}) — refusing pre-open, exceeds ceiling check cannot pass`, 75);
  }
  if (multRaw > sdkMaxMult * SCALE) {
    fail(`direct session open refused: chain fee multiplier ${(Number(multRaw) / 1e18).toFixed(2)}x exceeds ceiling ${sdkMaxMult}x`, 75);
  }
  // Live fee-ratio guard (#96): escrow was sized at plan fee;
  // a multiplier jump before open could breach fee<=50% escrow
  // or fee_max while still under the mult ceiling. Refuse
  // pre-open (attempt refunded). Fee ~= 0.0118 x multiplier.
  const liveFee = 0.0118 * (Number(multRaw) / 1e18) + OPEN_TIP_FLOP; // #141 total fee+tip vs unchanged caps
  if (liveFee > feeMax + 0.02 || (!tariffExempt && liveFee > 0.5 * escrowFlop + 0.02)) {
    fail(`fee ceiling: live fee ~${liveFee.toFixed(4)} exceeds fee_max ${feeMax} or 50% of escrow ${escrowFlop} at ${(Number(multRaw) / 1e18).toFixed(2)}x — refusing pre-open`, 75);
  }
  console.error(`sdk multi bridge: chain fee multiplier ${(Number(multRaw) / 1e18).toFixed(2)}x within ${sdkMaxMult}x ceiling; opening via=offer turns=${turns} escrow=${env.MAX_FLOP}`);
  // #122 live capacity pre-open gate: daemon fits cache is 60s
  // and bridge bare check read rate/cap but not reservations;
  // MinerCapacityFullyReserved (D-0542) burned fee+escrow x3 on
  // 22 Dec. SDK read at finalized head, fail pre-open (refunded).
  try {
    const capState = await retry429(() => readMinerCapacityState(client.api, miner), 'capacityState');
    // #125 fail-closed: missing capacity state (undefined on a
    // runtime without reservations) must not pass silently.
    if (!capState) fail('capacity pre-open: capacity state missing; refusing, no channel submitted', 75);
    const capFit = minerCapacity(capState);
    console.error(`sdk multi bridge: capacity122 cap=${capFit.cap} reserved=${capFit.reserved} rate=${capFit.rate} fits=${capFit.fits}${capFit.reason ? ' reason=' + capFit.reason : ''}`);
    if (!capFit.fits) fail(`capacity pre-open: miner capacity ${capFit.reason || 'does not fit'} cap=${capFit.cap} reserved=${capFit.reserved} rate=${capFit.rate}; no channel submitted`, 75);
  } catch (e) {
    if (String(e.message).includes('capacity pre-open')) throw e;
    fail(`capacity pre-open: capacity state unreadable (${String(e?.message || e).slice(0, 160)}); refusing, no channel submitted`, 75);
  }

  // #125 pre-open recheck at BEST head, right before submitting:
  // offers() checks used-nonce at finalized head, then offer
  // fetch/POST/prompt work races the dip pile-in — 22 Dec 23:09
  // UTC all 6 dip opens landed computeChannel.OfferNonceUsed
  // (fee burned, escrow not locked) though capacity fit and
  // expiry was ~350-700 blocks out. Re-read capacity + expiry +
  // used-nonce at best head immediately before open; a used/
  // expired/full offer is skipped zero-burn, unreadable state
  // fails closed. Returns {ok} or {ok:false, reason}.
  const recheckBeforeOpen = async (offer) => {
    try {
      // #131 fee/mult recheck immediately before open (was once,
      // before offer fetch/POST; direct chain open bypasses SDK
      // maxFeeMultiplierRaw assert). Same ceilings, exit-75 class.
      const q = client.api?.query?.transactionPayment?.nextFeeMultiplier;
      if (typeof q !== 'function') return { ok: false, reason: 'fee multiplier query unavailable at recheck' };
      const multNow = BigInt(String(await retry429(() => q(), 'recheckMult')));
      if (multNow > sdkMaxMult * SCALE) {
        return { ok: false, reason: `fee_ceiling multiplier ${(Number(multNow) / 1e18).toFixed(2)}x exceeds ceiling ${sdkMaxMult}x at recheck` };
      }
      const liveFeeNow = 0.0118 * (Number(multNow) / 1e18) + OPEN_TIP_FLOP; // #141 total fee+tip
      if (liveFeeNow > feeMax + 0.02 || (!tariffExempt && liveFeeNow > 0.5 * escrowFlop + 0.02)) {
        return { ok: false, reason: `fee_ceiling live fee ~${liveFeeNow.toFixed(4)} exceeds fee_max ${feeMax} or 50% escrow at recheck` };
      }
      const header = await retry429(() => client.api.rpc.chain.getHeader(), 'recheckHead');
      const bestHash = header.hash;
      const bestBlock = BigInt(header.number.toString());
      const capState = await retry429(() => readMinerCapacityState(client.api, miner, bestHash), 'recheckCapacity');
      if (!capState) return { ok: false, reason: 'capacity state missing at best head' };
      const capFit = minerCapacity(capState);
      if (!capFit.fits) return { ok: false, reason: `capacity ${capFit.reason || 'does not fit'} cap=${capFit.cap} reserved=${capFit.reserved} rate=${capFit.rate}` };
      if (offer) {
        if (BigInt(offer.expiry ?? 0) <= bestBlock + 60n) return { ok: false, reason: `offer expiry ${offer.expiry} <= best ${bestBlock}+60` };
        const at = await client.api.at(bestHash);
        const used = await retry429(() => at.query.computeChannel.usedOfferNonces(miner, offer.nonce), 'recheckNonce');
        if (used?.isSome) return { ok: false, reason: `nonce_used offer nonce already accepted at best ${bestBlock}` };
      }
      console.error(`sdk multi bridge: recheck124 ok best=${bestBlock} cap=${capFit.cap} reserved=${capFit.reserved}${offer ? ` expiry=${offer.expiry}` : ''}`);
      return { ok: true };
    } catch (e) {
      return { ok: false, reason: `recheck unreadable (${String(e?.message || e).slice(0, 160)})` };
    }
  };
  // #125 SDK FinalizedTransactionError never sets .name (it is
  // 'Error'), so name checks never fire; code/outcome are the
  // contract. A finalized dispatch failure opened no channel:
  // escrow not locked, only the open fee burned.
  const isFinalizedDispatch = (cause) => cause?.code === 'TRANSACTION_FINALIZED_FAILED'
    || cause?.outcome === 'finalized_failed' || cause?.name === 'FinalizedTransactionError';

  const options = {
    api: tippedOpenApi(client.api), signer: client.signer, miner, model, // #141 tip 0.1 + era 32, open only
    prompt: prompts[0], maxFlop: maxFlopRaw, maxTokens,
    maxDurationSeconds, via: 'offer', endpoint, headers: {},
    indexerUrl, maxFeeMultiplierRaw: sdkMaxMult * SCALE,
  };
  await ready();
  let rt = await createDirectSessionRuntime(options);
  // Reconnect/rotate on WS drop (#104): rebuild client+runtime
  // from the RPC pool; session/checkpoint state is local, miner
  // transport is HTTP, so settle can resume on a fresh socket.
  let rpcRotateIdx = 0;
  rpcReconnectHook = async (label) => {
    const list = rpcList(rpc);
    for (let k = 0; k < list.length; k++) {
      const rpcTry = list[(rpcRotateIdx + k) % list.length];
      try {
        const fresh = await sdk.FlopClient.createWithKeypair(rpcTry, pair, { expectedGenesisHash: profile.expectedGenesisHash });
        await fresh.api.query.system.number();
        const old = client;
        client = fresh;
        rt = await createDirectSessionRuntime({ ...options, api: tippedOpenApi(client.api), signer: client.signer }); // #141 re-wrap after RPC rotate
        rpcRotateIdx = (rpcRotateIdx + k + 1) % list.length;
        console.error(`rpc reconnected via ${rpcHost(rpcTry)} after ws-down on ${label}`);
        try { await old?.disconnect(); } catch { /* dead socket */ }
        return;
      } catch (e) {
        console.error(`rpc reconnect failed host=${rpcHost(rpcTry)}: ${String(e?.message || e).slice(0, 120)}`);
      }
    }
    throw new Error('rpc reconnect failed on all pool endpoints');
  };
  const identity = await rt.resolveIdentity();
  const structured = await rt.structuredChatOnly(identity);
  const version = structured ? STRUCTURED : 'flop.chat-turn.v1';
  const seed = randomAsU8a(32);
  const key = SessionKey.fromSeed(seed);
  const offers = await rt.offers(identity);
  // Expiry gate (17 Dec cap200 first fire): near-expiry offers
  // failed open on-chain and burned the open fee. Require expiry
  // headroom and prefer the longest-lived matching offer; refusal
  // here is pre-open (attempt refunded, no fee).
  let headBlock = 0n;
  try { headBlock = BigInt(String(await retry429(() => client.api.query.system.number(), 'head'))); } catch (e) { throw new Error(`RPC_FAILED head block unreadable, expiry gate fail-closed pre-open: ${e?.message || e}`); }
  const mine = offers.filter(({ offer }) => sameAccount(offer.miner, miner));
  const pickSigned = (list) => list.filter(({ offer }) => validEnclaveKey(offer.enclaveKey) && !offer.forward
    && u8aEq(offer.modelHash, identity.modelHash) && offer.precision === identity.precision
    && offer.minEscrow <= maxFlopRaw
    && offer.maxTurns >= (turns >= 17 ? 64 : turns)
    && offer.maxDuration >= rt.maxDuration
    && (headBlock === 0n || BigInt(offer.expiry ?? 0) > headBlock + 60n))
    .sort((a, b) => {
      const tier = (o) => { const e = BigInt(o.offer.expiry ?? 0); return headBlock > 0n && e >= headBlock + 600n ? 0 : headBlock > 0n && e >= headBlock + 120n ? 1 : 2; }; // longest-lived bucket first (#96)
      if (tier(a) !== tier(b)) return tier(a) - tier(b);
      const pa = BigInt(a.offer.pricePerGn ?? 0), pb = BigInt(b.offer.pricePerGn ?? 0);
      if (pa !== pb) return pa < pb ? -1 : 1;
      return Number(BigInt(b.offer.expiry ?? 0) - BigInt(a.offer.expiry ?? 0));
    });
  let signedList = pickSigned(mine);
  if (!isBare && !signedList.length && endpoint) {
    // #111 free POST /session/offer: ask miner to freshly sign
    // one spot offer (no body/auth/escrow; SDK LongSession
    // requestOffer, live-verified 20 Dec). One POST per open —
    // a signed-unused offer may hold miner capacity. Same
    // filters/signature path as listed offers; no bare open.
    try {
      const resp = await fetch(`${endpoint.replace(/\/+$/, '')}/session/offer`,
        { method: 'POST', redirect: 'error', credentials: 'omit', signal: AbortSignal.timeout(10_000) });
      if (resp.status === 200) {
        const text = await cappedOfferText(resp, 16 * 1024);
        if (text !== undefined) {
          const fresh = offerFromRow(JSON.parse(text));
          if (sameAccount(fresh.offer.miner, miner)) {
            mine.push(fresh);
            signedList = pickSigned(mine);
            console.error(`sdk multi bridge: POST /session/offer fresh signed offer maxDur=${fresh.offer.maxDuration} minEsc=${fresh.offer.minEscrow} usable=${signedList.length > 0}`);
          }
        }
      } else {
        console.error(`sdk multi bridge: POST /session/offer status=${resp.status} (no offer)`);
      }
    } catch (e) {
      console.error(`sdk multi bridge: POST /session/offer failed ${String(e?.message || e).slice(0, 120)}`);
    }
  }
  let bareChosenOffer = null;
  if (isBare) {
    // Pin enclave: fresh POST first (same #111 route), else any
    // live listed offer from this miner/model (terms ignored).
    let enclaveKey = null;
    try {
      const resp = await fetch(`${endpoint.replace(/\/+$/, '')}/session/offer`,
        { method: 'POST', redirect: 'error', credentials: 'omit', signal: AbortSignal.timeout(10_000) });
      if (resp.status === 200) {
        const text = await cappedOfferText(resp, 16 * 1024);
        if (text !== undefined) {
          const fresh = offerFromRow(JSON.parse(text));
          if (sameAccount(fresh.offer.miner, miner) && u8aEq(fresh.offer.modelHash, identity.modelHash) && validEnclaveKey(fresh.offer.enclaveKey)) enclaveKey = fresh.offer.enclaveKey;
          console.error(`sdk multi bridge: bare POST /session/offer enclave pinned=${!!enclaveKey}`);
        }
      } else console.error(`sdk multi bridge: bare POST /session/offer status=${resp.status}`);
    } catch (e) { console.error(`sdk multi bridge: bare POST /session/offer failed ${String(e?.message || e).slice(0, 120)}`); }
    if (!enclaveKey) {
      const listed = mine.find(({ offer }) => validEnclaveKey(offer.enclaveKey) && !offer.forward && u8aEq(offer.modelHash, identity.modelHash)
        && offer.precision === identity.precision && BigInt(offer.expiry ?? 0) > headBlock);
      if (listed) enclaveKey = listed.offer.enclaveKey;
    }
    if (!enclaveKey) {
      // Info-proof fallback (#115 live: quantnode POST /session/offer
      // hangs >35s, mailbox empty, but /session/info-proof answers
      // ready in ~5s): enclave signs fresh challenge over genesis +
      // miner account + model identity + ready. Extract enclave_key,
      // then verify signature/account/genesis/model against chain
      // identity. Self-claimed account is the residual risk; bounded
      // by escrow cap + reclaim, and session/info must match after open.
      try {
        const challenge = randomAsU8a(32);
        const proof = await fetchSessionInfoProof(endpoint.replace(/\/+$/, ''), challenge);
        const ekHex = proof?.enclave_key;
        if (typeof ekHex === 'string' && /^[0-9a-f]{64}$/.test(ekHex)) {
          const ek = Uint8Array.from(Buffer.from(ekHex, 'hex'));
          const expectedIdentity = { ...identity, backendModelName: proof.model_identity?.backend_model_name || identity.registryModel };
          const verified = verifySessionInfoProof(proof, {
            genesisHash: rt.genesisHash, account: decodeAddress(miner), enclaveKey: ek,
            challenge, modelIdentityHash: modelIdentityHash(expectedIdentity),
          });
          if (verified) { enclaveKey = ek; console.error('sdk multi bridge: bare enclave pinned via info-proof (ready, signature verified)'); }
          else console.error('sdk multi bridge: bare info-proof verification failed');
        }
      } catch (e) { console.error(`sdk multi bridge: bare info-proof failed ${String(e?.message || e).slice(0, 120)}`); }
    }
    if (validEnclaveKey(enclaveKey)) enclaveKey = asEnclaveKey(enclaveKey); // #141 Uint8Array for SDK 0.19 info()
    if (!validEnclaveKey(enclaveKey)) throw new Error('bare open refused pre-open: no valid 32-byte non-zero enclave key from fresh/live offer or info-proof; no channel submitted');
    // Miner rejects /session/open when escrow < its minimum
    // (live 20 Dec: min 5.5 vs escrow 1.45, fee sunk, escrow
    // reclaim). Known listed-offer minimum above escrow =
    // refuse pre-open; no listed offer (info-proof supply)
    // proceeds, minimum unknown.
    const knownMins = mine.map(({ offer }) => offer.minEscrow).filter((v) => v !== undefined && v !== null);
    if (knownMins.length && knownMins.every((v) => BigInt(v) > maxFlopRaw)) {
      throw new Error(`bare open refused pre-open: miner minimum escrow ${knownMins[0]} > escrow ${escrowFlop}; no channel submitted`);
    }
    // Live floor + balance-floor guards, fail-closed pre-open.
    const q = client.api.query;
    const [rateRaw, capRaw, acct] = await Promise.all([
      retry429(() => q.computeChannel.minerCapacityReservationRate(miner), 'bareRate'),
      retry429(() => q.hwCalibration.benchmarkBurstCaps(miner), 'bareCap'),
      retry429(() => q.system.account(rt.agentAddress), 'bareBalance'),
    ]);
    const cap = capRaw?.isSome ? BigInt(capRaw.unwrap().capGflopsPerSec.toString()) : 0n;
    const rate = rateRaw?.isSome ? BigInt(rateRaw.unwrap().toString()) : cap;
    const tariff = BigInt(client.api.consts.computeChannel.unconsentedReservationTariff.toString());
    const maxBlocks = BigInt(client.api.consts.computeChannel.maxUnconsentedSessionBlocks.toString());
    if (rt.maxDuration > maxBlocks) throw new Error(`bare duration ${rt.maxDuration} > maxUnconsentedSessionBlocks ${maxBlocks}; no channel submitted`);
    if (rate <= 0n || cap <= 0n) throw new Error('bare open refused pre-open: miner has no live calibrated rate/cap; no channel submitted');
    const floorRaw = rate * rt.maxDuration * tariff;
    const bareCap = Number(env.BARE_ESCROW_CAP || '1.5');
    if (!(bareCap > 0 && bareCap <= 2.5)) throw new Error(`BARE_ESCROW_CAP must be (0,2.5], got ${env.BARE_ESCROW_CAP}`);
    if (escrowFlop > bareCap) throw new Error(`bare escrow ${escrowFlop} > canary cap ${bareCap}; no channel submitted`);
    if (maxFlopRaw * 100n < floorRaw * 102n) throw new Error(`bare escrow ${escrowFlop} below live floor ${(Number(floorRaw)/1e18).toFixed(4)} x1.02 (rate=${rate} duration=${rt.maxDuration} tariff=${tariff}); no channel submitted`);
    const freeRaw = BigInt(acct.data.free.toString());
    const balFloor = Number(env.BALANCE_FLOOR_FLOP || '10');
    // #131 daemon passes decided floor (probe 3.0, else 10); reject others fail-closed
    if (![3, 10].includes(balFloor)) throw new Error(`BALANCE_FLOOR_FLOP must be 3 (probe) or 10, got ${env.BALANCE_FLOOR_FLOP}; no channel submitted`);
    const feeRaw = BigInt(Math.ceil(feeEstimate * 1e18));
    if (freeRaw - maxFlopRaw - feeRaw < BigInt(Math.floor(balFloor * 1e18))) throw new Error(`bare open refused: balance ${(Number(freeRaw)/1e18).toFixed(3)} - escrow ${escrowFlop} - fee ${feeEstimate} below floor ${balFloor}; no channel submitted`);
    console.error(`sdk multi bridge: bare open rate=${rate} cap=${cap} duration=${rt.maxDuration} floor=${(Number(floorRaw)/1e18).toFixed(4)} escrow=${escrowFlop} allowance_gn=${rate * rt.maxDuration} maxTurns=${turns}`);
    const recheck = await recheckBeforeOpen(null);
    if (!recheck.ok) fail(`${recheck.reason.startsWith('fee_ceiling') ? 'fee ceiling' : 'capacity'} pre-open recheck131: ${recheck.reason}; no channel submitted`, 75);
    const nonce = BigInt(u8aToHex(randomAsU8a(8)));
    const expectedId = channelIdV1(rt.genesisHash, decodeAddress(rt.agentAddress), decodeAddress(miner), nonce);
    let openedTx;
    try {
      openedTx = await rt.chain.openChannel({
        miner, modelHash: identity.modelHash, measuredRoot: identity.measuredRoot,
        decodePolicyHash: identity.decodePolicyHash, precision: identity.precision,
        enclaveKey, agentKey: key.publicKey, maxTurns: turns,
        maxDuration: rt.maxDuration, reattestEvery: 1, escrow: maxFlopRaw, nonce,
      });
    } catch (cause) {
      if (isFinalizedDispatch(cause)) { channelId = null; throw new Error(`dispatch_failed ${String(cause?.message || cause).slice(0, 240)}; no channel opened, escrow not locked`, { cause }); }
      channelId = expectedId;
      throw new Error(`bare open outcome unknown; reconcile this channel at finality before retrying (channel ${u8aToHex(expectedId)}) cause=${String(cause?.message || cause).slice(0,240)}`, { cause });
    }
    channelId = openedTx.channelId;
    bareChosenOffer = { enclaveKey, maxTurns: turns };
  }
  const signed = isBare ? null : signedList[0];
  if (!isBare && !signed) {
    const diag = mine.map(({ offer }) => `fwd=${!!offer.forward} model=${u8aEq(offer.modelHash, identity.modelHash)} prec=${offer.precision}/${identity.precision} minEsc=${offer.minEscrow} maxTurns=${offer.maxTurns} maxDur=${offer.maxDuration}/${rt.maxDuration} expiry=${offer.expiry} head=${headBlock}`).join(' | ');
    console.error(`sdk multi bridge: offer reject diag miner_offers=${mine.length} ${diag.slice(0, 900)}`);
    throw new Error(`no live signed offer matches the miner, model, escrow, duration and maxTurns>=${turns >= 17 ? 64 : turns}; verify the offer source or wait for fresh terms. No channel was submitted`);
  }
  // Try up to 3 offers: ancient-birth/invalid-tx is proven
  // never-included, safe to retry next offer (live 17 Dec).
  let openedTx = isBare ? { channelId } : null; let lastCause = null;
  let chosenOffer = isBare ? bareChosenOffer : signed.offer;
  for (const cand of (isBare ? [] : signedList.slice(0, 3))) {
    const accepted = {
      agent: rt.agentAddress, offer: cand.offer, measuredRoot: identity.measuredRoot,
      decodePolicyHash: identity.decodePolicyHash, agentKey: key.publicKey, escrow: maxFlopRaw,
    };
    const open = { ...accepted, minerSignature: cand.minerSignature,
      agentSignature: signOfferAcceptance(rt.genesisHash, accepted, key) };
    const expectedId = channelIdV1(rt.genesisHash, decodeAddress(rt.agentAddress), decodeAddress(miner), cand.offer.nonce);
    // #125 best-head recheck immediately before submit; a
    // nonce used in the pile-in is skipped zero-burn.
    const recheck = await recheckBeforeOpen(cand.offer);
    if (!recheck.ok) {
      console.error(`sdk multi bridge: recheck124 skip offer nonce=${cand.offer.nonce}: ${recheck.reason}`);
      lastCause = new Error(`recheck124 ${recheck.reason}`);
      continue;
    }
    try { openedTx = await rt.chain.openChannelWithOffer(open); chosenOffer = cand.offer; break; }
    catch (cause) {
      lastCause = cause;
      const msg = String(cause?.message || cause);
      if (/ancient birth|Invalid Transaction/i.test(msg)) {
        console.error(`sdk multi bridge: offer nonce=${cand.offer.nonce} invalid-tx (${msg.slice(0,120)}), trying next offer`);
        continue;
      }
      if (isFinalizedDispatch(cause)) { channelId = null; throw new Error(`dispatch_failed ${msg.slice(0,240)}; no channel opened, escrow not locked`, { cause }); }
      channelId = expectedId;
      throw new Error(`offer open outcome unknown; reconcile this channel at finality before retrying (channel ${u8aToHex(expectedId)}) cause=${msg.slice(0,240)}`, { cause });
    }
  }
  if (!openedTx) {
    const msg = String(lastCause?.message || lastCause || '');
    if (msg.startsWith('recheck124')) fail(`${msg.includes('nonce_used') ? 'nonce_used' : msg.includes('fee_ceiling') ? 'fee ceiling' : 'capacity'} pre-open ${msg}; no channel submitted`, 75);
    throw new Error(`all ${Math.min(3, signedList.length)} offers invalid-tx (ancient birth); no channel submitted`, { cause: lastCause });
  }
  channelId = openedTx.channelId;
  if (chosenOffer && validEnclaveKey(chosenOffer.enclaveKey)) chosenOffer.enclaveKey = asEnclaveKey(chosenOffer.enclaveKey); // #141 Uint8Array
  const channelHex = u8aToHex(channelId);
  // Wallet-lock release proof for the daemon (#96): nonce is
  // consumed only now that openChannelWithOffer returned.
  try {
    if (env.FLOP_DIR && env.SESSION_ATTEMPT_ID) {
      fs.mkdirSync(path.join(env.FLOP_DIR, 'state'), { recursive: true });
      fs.writeFileSync(path.join(env.FLOP_DIR, 'state', `session_opened-${env.SESSION_ATTEMPT_ID}`), channelHex);
    }
  } catch { /* daemon falls back to its 900s cap */ }
  console.error(`sdk multi bridge: channel ${channelHex} opened via=${via} maxTurns=${chosenOffer.maxTurns}`);

  // --- session phase (mirrors runDirectSession) ---
  let session = null;
  const receipts = outerReceipts;
  let stoppedReason = null;
  // Acked checkpoint prefix: only turns the miner checkpointed can
  // settle cooperatively. A verified-but-unacked tail (ack 401)
  // must never enter the claim root/Gn (live 17 Dec session A).
  let ackedCheckpoint = null;
  let forceAttempted = false;
  const ackedGn = () => ackedCheckpoint ? ackedCheckpoint.aggregateGn : 0n;
  const refund = async () => {
    const deadlineMs = Date.now() + 120_000;
    for (;;) {
      const { block, channel } = await retry429(() => rt.snapshot(channelId), 'snapshot');
      if (!channel) throw new Error('opened channel disappeared from finalized state');
      if (channel.state === 'Closed') return;
      if (channel.state === 'Open' && block > channel.openedAt + channel.maxDuration) {
        await retry429(() => rt.chain.timeout(channelId), 'timeout');
        return;
      }
      if (!['PendingAck', 'Open'].includes(channel.state)) throw new Error(`cannot refund channel in ${channel.state}`);
      // Never wait out maxDuration inside the wrapper (live B:
      // 4200s wrapper kill, empty record). Reclaim handles expiry.
      if (Date.now() > deadlineMs) {
        console.error(`sdk multi bridge: refund deferred to reclaim channel=${channelHex} state=${channel.state}`);
        return;
      }
      await sleepMs(6000);
    }
  };
  const evidencePresent = async () => {
    try {
      const q = client.api?.query?.computeChannel?.channelToplocEvidence;
      if (typeof q !== 'function') return null;
      const v = await retry429(() => q(channelId), 'toplocEvidence');
      const present = !!(v && (v.isSome === true || (v.isSome === undefined && String(v) !== 'None' && String(v) !== '')));
      const status = present ? 'some' : 'none';
      if (outerEvidenceStatus !== status) { outerEvidenceStatus = status; console.error(`sdk multi bridge: toploc evidence=${status}`); }
      return present;
    } catch (e) { if (outerEvidenceStatus !== 'unknown') { outerEvidenceStatus = 'unknown'; console.error(`sdk multi bridge: toploc evidence=unknown query failed: ${e?.message || e}`); } return null; }
  };
  const waitForSettlement = async () => {
    const gn = ackedGn();
    for (;;) {
      const { block, channel } = await retry429(() => rt.snapshot(channelId), 'snapshot');
      if (!channel || channel.state !== 'Open') throw new Error('cannot settle without a finalized Open channel');
      const caps = [channel.snapshotCap, channel.currentCap].filter((v) => v !== null && v !== undefined);
      const cap = caps.length ? caps.reduce((a, b) => a < b ? a : b) : null;
      if (block > channel.openedAt + channel.maxDuration || (cap !== null && gn > 0n && (cap <= 0n || gn > cap * channel.maxDuration))) {
        await refund();
        throw new Error('channel refunded: verified work cannot settle within its calibrated lifetime');
      }
      const elapsed = block > channel.authoredOpenedAt ? block - channel.authoredOpenedAt : 1n;
      const duration = elapsed < channel.maxDuration ? elapsed : channel.maxDuration;
      if (cap === null || gn <= cap * duration) return block;
      // Cap-allowance wait must not eat the 900s close reserve
      // (#96): stop waiting at expiry-900 and let reclaim track.
      const remaining = channel.openedAt + channel.maxDuration - block;
      if (remaining <= BigInt(Math.floor(TURN_BUDGET_MS / 1000))) {
        throw Object.assign(new Error(`cooperative close not settled; cap allowance wait hit close reserve remaining_blocks=${remaining} (reclaim tracks channel)`), { code: 'RECONCILIATION_UNKNOWN' });
      }
      await sleepMs(6000);
    }
  };
  const coopClaim = () => {
    const cp = ackedCheckpoint;
    return {
      channelId, finalRoot: cp.finalRoot, aggregateGn: cp.aggregateGn,
      payable: maxFlopRaw,
      agentReceiptSig: session.agent.signCheckpoint(cp.finalRoot, cp.aggregateGn, maxFlopRaw),
      claimedMeasuredRoot: identity.measuredRoot, transcriptRef: null,
    };
  };
  const forceClaim = () => {
    const cp = ackedCheckpoint;
    return {
      channelId, finalRoot: cp.finalRoot, aggregateGn: cp.aggregateGn,
      payable: cp.payable, claimedMeasuredRoot: identity.measuredRoot,
      agentReceiptSig: cp.agentReceiptSig, transcriptRef: null,
      verifiedTurns: buildVerifiedTurns(new TranscriptBlob(channelId, session.turns.slice(0, cp.throughTurn + 1))),
      cooperative: false,
    };
  };
  // Poll for miner evidence/settle instead of force-settling into
  // RequiredToplocEvidenceMissing (proven fee burn). Returns
  // settlement, 'force' when evidence present but still Open past
  // grace, or throws with channel state for reclaim tracking.
  const pollEvidenceSettle = async (scanFrom) => {
    const wrapperBudgetMs = Number(env.WRAPPER_TIMEOUT_SECS || (maxDurationSeconds + 600)) * 1000;
    const deadline = bridgeStartedMs + wrapperBudgetMs - 120_000; // poll the full wrapper budget, not 600s (#96)
    const pollStartedMs = Date.now();
    for (;;) {
      const { block, channel } = await retry429(() => rt.snapshot(channelId), 'snapshot');
      if (!channel) throw new Error('channel disappeared during close poll');
      if (channel.state === 'Closed') {
        return { channelId, txHash: null, cooperative: null, aggregateGn: ackedGn(), settlement_unknown_closed: true, channel_state: 'Closed' };
      }
      if (channel.state === 'Settling') {
        return { channelId, txHash: null, cooperative: null, force_posted: false, settlement_unknown_closed: true, channel_state: 'Settling', aggregateGn: ackedGn() };
      }
      const ev = await evidencePresent();
      const expired = block > channel.openedAt + channel.maxDuration;
      const remainingBlocks = channel.openedAt + channel.maxDuration - block;
      // #112: evidence present + cooperative close already
      // failed once => force after 120s grace, not only at
      // expiry-900. Live 20 Dec: 8/8 sessions sat ~25m in
      // silent poll while voucher mint waited on this gate.
      if (ev === true && channel.state === 'Open' && !expired && (remainingBlocks <= BigInt(Math.floor(TURN_BUDGET_MS / 1000)) || Date.now() - pollStartedMs > 120_000)) return 'force';
      if (Date.now() > deadline || (expired && ev !== true)) {
        throw Object.assign(new Error(`cooperative close not settled; evidence=${ev} state=${channel.state} expired=${expired} (reclaim tracks channel)`), { code: 'RECONCILIATION_UNKNOWN' });
      }
      await sleepMs(20_000);
    }
  };
  const settlePrefix = async () => {
    if (!ackedCheckpoint) throw new Error('no acked checkpoint to settle');
    // Refresh session-auth challenge before cooperative close
    // too (ack-401 at settle stage, live 18 Dec) (#96).
    try { await Promise.race([rt.info(channelId, key, chosenOffer.enclaveKey), sleepMs(30_000).then(() => { throw new Error('pre-close info timeout 30s'); })]); } catch (e) { console.error(`sdk multi bridge: pre-close challenge refresh failed: ${e?.message || e}`); }
    // #116 close-early: fire the coop close NOW (turn-end),
    // then wait for allowance maturity concurrently. rt.close
    // scans finalized events until channel expiry, so a miner
    // that rejects early leaves the promise pending — never
    // await it unbounded after allowance (race + grace below).
    let early = null;
    const settleStartedMs = Date.now();
    if (closeEarly) {
      console.error(`sdk multi bridge: close_early=1 initiating coop close at turn-end acked_gn=${ackedGn()}`);
      early = rt.close(coopClaim(), key, undefined)
        .then((result) => ({ result }), (error) => ({ error }));
    } else closeEarlyOutcome = 'off';
    const scanFrom = await waitForSettlement();
    settleWaitMs = Date.now() - settleStartedMs;
    if (early) {
      const raced = await Promise.race([
        early, sleepMs(120_000).then(() => ({ pending: true })),
      ]);
      if (raced.result) {
        closeEarlyOutcome = 'settled';
        console.error(`sdk multi bridge: close_early settled during/just after allowance wait settle_wait_ms=${settleWaitMs}`);
        return raced.result;
      }
      if (raced.error) {
        if (raced.error?.code === 'TERMINAL_OUTCOME') throw raced.error;
        closeEarlyOutcome = 'rejected';
        console.error(`sdk multi bridge: close_early rejected (${String(raced.error?.message || raced.error).slice(0, 200)}) — normal close after allowance`);
      } else {
        // Miner accepted/queued but settle not finalized in
        // grace: evidence may already be published. Poll it
        // (force after grace when present, #112) instead of
        // double-posting the same claim.
        closeEarlyOutcome = 'pending';
        console.error('sdk multi bridge: close_early pending after allowance+grace — evidence poll');
        const polled = await pollEvidenceSettle(scanFrom);
        if (polled !== 'force') return polled;
        if (forceAttempted) throw new Error('force settle already attempted once');
        forceAttempted = true;
        const recheck = await retry429(() => rt.snapshot(channelId), 'snapshot');
        if (recheck.channel?.state !== 'Open' || await evidencePresent() !== true || recheck.block > recheck.channel.openedAt + recheck.channel.maxDuration) throw Object.assign(new Error('force settle aborted: state/evidence changed on recheck (reclaim tracks channel)'), { code: 'RECONCILIATION_UNKNOWN' });
        const forced = await rt.chain.forceSettle(forceClaim());
        return { ...forced, cooperative: false, force_posted: true };
      }
    }
    try {
      const result = await retry429(() => rt.close(coopClaim(), key, scanFrom), 'close');
      if (!result) throw new Error('miner has no cooperative chain submitter');
      return result;
    } catch (closeError) {
      const msg = closeError instanceof Error ? closeError.message : String(closeError);
      console.error(`sdk multi bridge: cooperative close error code=${closeError?.code || ''} msg=${msg.slice(0, 300)} acked_turns=${ackedCheckpoint.throughTurn + 1} acked_gn=${ackedGn()}`);
      if (closeError?.code === 'TERMINAL_OUTCOME') throw closeError;
      // 409 / RECONCILIATION_UNKNOWN / timeout: miner may still be
      // publishing DA+TOPLOC+settle. Poll, never immediate force.
      const polled = await pollEvidenceSettle(scanFrom);
      if (polled !== 'force') return polled;
      if (forceAttempted) throw new Error('force settle already attempted once');
      forceAttempted = true;
      const recheck = await retry429(() => rt.snapshot(channelId), 'snapshot');
      if (recheck.channel?.state !== 'Open' || await evidencePresent() !== true || recheck.block > recheck.channel.openedAt + recheck.channel.maxDuration) throw Object.assign(new Error('force settle aborted: state/evidence changed on recheck (reclaim tracks channel)'), { code: 'RECONCILIATION_UNKNOWN' });
      const forced = await rt.chain.forceSettle(forceClaim());
      return { ...forced, cooperative: false, force_posted: true };
    }
  };

  try {
    let opened;
    let remainingBlocks;
    const openWaitDeadline = Date.now() + 600_000;
    for (;;) {
      const { block, channel } = await retry429(() => rt.snapshot(channelId), 'snapshot');
      if (!channel) throw new Error('opened channel missing from finalized state');
      if (channel.state === 'Open') {
        opened = channel;
        remainingBlocks = opened.openedAt + opened.maxDuration - block;
        break;
      }
      if (channel.state !== 'PendingAck') throw new Error(`unexpected channel state ${channel.state}`);
      if (Date.now() > openWaitDeadline) throw new Error('ACK_TIMEOUT miner acknowledgement timed out (never-ack)');
      await rt.pause();
    }
    if (!sameAccount(opened.miner, miner) || !u8aEq(opened.agentKey, key.publicKey)
      || !u8aEq(opened.modelHash, identity.modelHash) || !u8aEq(opened.measuredRoot, identity.measuredRoot)
      || !u8aEq(opened.decodePolicyHash, identity.decodePolicyHash) || opened.precision !== identity.precision
      || opened.escrow !== maxFlopRaw) throw new Error('finalized channel identity mismatch');
    if (!u8aEq(chosenOffer.enclaveKey, opened.enclaveKey)) throw new Error('offer enclave key mismatch');
    // #122/#141 SDK 0.19 info(id,key,enclaveKey): missing/non-Uint8Array key throws
    // x-flop-session-key: 0x and gateway miners misroute (burn).
    if (!chosenOffer.enclaveKey || chosenOffer.enclaveKey.length === 0) throw new Error('enclave key missing: refusing info() without session routing key (#122)');
    const info = await rt.info(channelId, key, chosenOffer.enclaveKey);
    const advertised = info.modelIdentity;
    if (!sameAccount(info.minerAddress, miner) || !u8aEq(info.enclaveKey, opened.enclaveKey)) {
      throw new Error('miner /session/info enclave key or miner mismatch');
    }
    if (!advertised || !info.isReady || advertised.requestedSlug !== model
      || advertised.registryModel !== identity.registryModel || advertised.registryVersion !== identity.registryVersion
      || !u8aEq(advertised.modelHash, identity.modelHash) || !u8aEq(advertised.measuredRoot, identity.measuredRoot)
      || !u8aEq(advertised.decodePolicyHash, identity.decodePolicyHash) || advertised.precision !== identity.precision) {
      throw new Error('miner /session/info model identity mismatch or not ready');
    }
    const transport = rt.transport(channelId, key, remainingBlocks);
    session = outerSession = ChannelSession.fromOpenChannel({
      chain: rt.chain, transport, enclaveKey: opened.enclaveKey, agentKey: key,
      measuredRoot: identity.measuredRoot, modelIdentity: advertised,
      maxUnackedGn: info.maxUnackedGn, basePerTurn: rt.basePerTurn,
    }, { channelId, decodePolicyHash: identity.decodePolicyHash, escrow: maxFlopRaw, pricePerGn: opened.pricePerGn });
    await rt.open(channelId, key);

    // Channel wall-clock deadline (openedAt blocks ~ duration secs).
    const channelDeadlineMs = Date.now() + maxDurationSeconds * 1000 * Number(remainingBlocks) / Number(rt.maxDuration);
    const messages = [];
    let lastReply = '';
    const turnLatenciesMs = [];
    const capRate = (opened.snapshotCap === null || opened.currentCap === null)
      ? 0n : opened.snapshotCap < opened.currentCap ? opened.snapshotCap : opened.currentCap;
    // Settleable ceiling: Gn <= cap x elapsed at settle landing;
    // reserve the full 900s close reserve before expiry (#96,
    // was 300 while close reserve elsewhere was 900).
    const reserveBlocks = BigInt(Math.floor(TURN_BUDGET_MS / 1000));
    const settleableCeilingGn = capRate > 0n && opened.maxDuration > reserveBlocks
      ? capRate * (opened.maxDuration - reserveBlocks) : 0n;
    console.error(`sdk multi bridge: cap_rate=${capRate} settleable_ceiling_gn=${settleableCeilingGn} history_tokens=${historyTokens}`);
    // #117 adaptive target: min(cap*(duration-margin),
    // (escrow-0.02)/pricePerGn, ceiling TARGET_GN). Live cap/
    // price from the opened channel; unknown cap/price drops
    // that term. Stop at 97.5% (below), precision final turn
    // scales the dossier to 96% of the remainder.
    const pricePerGnRaw = BigInt(opened.pricePerGn ?? 0);
    let adaptiveTargetGn = targetGn > 0 ? BigInt(Math.floor(targetGn)) : null;
    if (capRate > 0n) {
      const byCap = capRate * BigInt(Math.max(0, maxDurationSeconds - settleMarginBlocks));
      adaptiveTargetGn = adaptiveTargetGn === null || byCap < adaptiveTargetGn ? byCap : adaptiveTargetGn;
    }
    if (pricePerGnRaw > 0n) {
      const headroom = maxFlopRaw > 20_000_000_000_000_000n ? maxFlopRaw - 20_000_000_000_000_000n : 0n;
      const byEscrow = headroom / pricePerGnRaw;
      adaptiveTargetGn = adaptiveTargetGn === null || byEscrow < adaptiveTargetGn ? byEscrow : adaptiveTargetGn;
    }
    outerAdaptiveTargetGn = adaptiveTargetGn === null ? null : adaptiveTargetGn.toString();
    console.error(`sdk multi bridge: adaptive117 target_gn=${adaptiveTargetGn} ceiling=${targetGn || '-'} margin_blocks=${settleMarginBlocks} price_per_gn_raw=${pricePerGnRaw}`);
    let charsPerToken = null; let gnPerToken = null; let pacedMs = 0;
    let lastInfoRefreshMs = Date.now();
    for (let t = 0; t < turns; t++) {
      const projectedTurnMs = turnLatenciesMs.length
        ? Math.max(turnLatenciesMs[turnLatenciesMs.length - 1] * 1.15,
            turnLatenciesMs.reduce((a, b) => a + b, 0) / turnLatenciesMs.length,
            Math.max(...turnLatenciesMs)) + 30_000 // ack/checkpoint allowance (#96)
        : 180_000;
      if (t > 0 && channelDeadlineMs - Date.now() <= TURN_BUDGET_MS + projectedTurnMs) {
        stoppedReason = outerStopped = `deadline: ${Math.max(0, Math.round((channelDeadlineMs - Date.now()) / 1000))}s left <= close ${TURN_BUDGET_MS/1000}s + projected turn ${Math.round(projectedTurnMs/1000)}s`;
        console.error(`sdk multi bridge: stopping before turn ${t + 1}: ${stoppedReason}`);
        break;
      }
      if (turns <= 12 && t > 0 && t < 3 && promptGenEnabled) {
        // Follow-up from the miner's actual last reply, only when
        // the channel can afford generation (<=75s total, 30s per
        // attempt) AND still keep the full turn+close budget.
        // Otherwise the static pool follow-up is used untouched.
        if (channelDeadlineMs - Date.now() > TURN_BUDGET_MS + 45_000 + projectedTurnMs) {
          const gen = await maybeGeneratePrompt(
            'followup', prompts[t], 15_000, 45_000, lastReply.slice(0, 3000));
          promptSources[t] = gen.source; promptGenReasons[t] = gen.reason || null;
          if (gen.source !== 'fallback') prompts[t] = gen.prompt;
          console.error(`sdk multi bridge: prompt-gen kind=followup turn=${t + 1} source=${gen.source} attempts=${gen.attempts} latency_ms=${gen.latencyMs}`);
        } else {
          console.error(`sdk multi bridge: prompt-gen kind=followup turn=${t + 1} source=fallback attempts=0 latency_ms=0 (deadline)`);
        }
        if (channelDeadlineMs - Date.now() <= TURN_BUDGET_MS) {
          stoppedReason = outerStopped = `deadline: ${Math.max(0, Math.round((channelDeadlineMs - Date.now()) / 1000))}s left <= close budget`;
          console.error(`sdk multi bridge: stopping before turn ${t + 1}: ${stoppedReason}`);
          break;
        }
      }
      // #119 early latency abort (backtest: settled avg 73s vs
      // unsettled 108s, avg90-110 settled 0/5): first turn >105s
      // or avg of first 2 >100s -> settle acked prefix now.
      if (ackedCheckpoint && turnLatenciesMs.length >= 1 && turnLatenciesMs.length <= 2) {
        const firstMs = turnLatenciesMs[0];
        const avg2Ms = turnLatenciesMs.length === 2 ? (turnLatenciesMs[0] + turnLatenciesMs[1]) / 2 : 0;
        if ((turnLatenciesMs.length === 1 && firstMs > 105_000) || (turnLatenciesMs.length === 2 && avg2Ms > 100_000)) {
          stoppedReason = outerStopped = `latency119: first=${Math.round(firstMs/1000)}s avg2=${Math.round(avg2Ms/1000)}s slow miner, settling acked prefix after ${turnLatenciesMs.length} turns`;
          console.error(`sdk multi bridge: stopping before turn ${t + 1}: ${stoppedReason}`);
          break;
        }
      }
      // #125 slow-turn bank (Kriptolia): any completed turn
      // >150s after >=2 acked turns -> close and bank the acked
      // prefix instead of feeding a slowing miner more turns
      // into the settle-evidence leak. First turns keep the
      // stricter latency119 rule above.
      if (ackedCheckpoint && turnLatenciesMs.length >= 2) {
        const lastMs = turnLatenciesMs[turnLatenciesMs.length - 1];
        if (lastMs > 150_000) {
          stoppedReason = outerStopped = `slow_turn125: last=${Math.round(lastMs/1000)}s >150s, banking acked prefix after ${turnLatenciesMs.length} turns`;
          console.error(`sdk multi bridge: stopping before turn ${t + 1}: ${stoppedReason}`);
          break;
        }
      }
      // Long latency abort: slow miners cannot finish 30 turns
      // in 3600s; settle the verified prefix instead of
      // stranding escrow at the deadline.
      if (isLong && turnLatenciesMs.length >= 3) {
        const avgMs = turnLatenciesMs[turnLatenciesMs.length - 1] * 1.15;
        const remainingMs = channelDeadlineMs - Date.now();
        // Projected finish: if one more average turn cannot fit
        // with the close buffer, settle prefix now. Fast miners
        // run 100+ turns; slow miners stop early, never strand.
        if (avgMs + TURN_BUDGET_MS > remainingMs) {
          stoppedReason = outerStopped = `latency: avg turn ${Math.round(avgMs / 1000)}s, next turn + close budget exceeds ${Math.round(remainingMs / 1000)}s left after ${turnLatenciesMs.length} turns`;
          console.error(`sdk multi bridge: stopping before turn ${t + 1}: ${stoppedReason}`);
          break;
        }
      }
      if (settleableCeilingGn > 0n && receipts.length > 0) {
        const lastGn = receipts[receipts.length - 1].gN;
        if (ackedGn() + lastGn * 12n / 10n > settleableCeilingGn) {
          stoppedReason = outerStopped = `cap_ceiling: acked_gn=${ackedGn()} + projected ${lastGn * 12n / 10n} > settleable ${settleableCeilingGn} (cap ${capRate})`;
          console.error(`sdk multi bridge: stopping before turn ${t + 1}: ${stoppedReason}`);
          break;
        }
      }
      // Refresh session-auth challenge before TTL expiry (ack 401
      // live at turn 16): rt.info updates the closure challenge.
      if (t > 0 && (t % 3 === 0 || Date.now() - lastInfoRefreshMs > 240_000)) { // ack-401 cadence (#96)
        let refreshed = false;
        for (let attempt = 0; attempt < 2 && !refreshed; attempt++) {
          try { await rt.info(channelId, key, chosenOffer.enclaveKey); lastInfoRefreshMs = Date.now(); refreshed = true; console.error(`sdk multi bridge: session challenge refreshed before turn ${t + 1}`); }
          catch (e) { console.error(`sdk multi bridge: challenge refresh attempt ${attempt + 1} failed: ${e?.message || e}`); if (attempt === 0) await sleepMs(3000); }
        }
        if (!refreshed && ackedCheckpoint) { stoppedReason = outerStopped = 'challenge_refresh_failed: settling acked prefix, no unackable turn served'; break; }
      }
      // #117 paced turns fill allowance: spread turns over
      // the allowance window (target/capRate) instead of
      // finishing early and idling to maturity. Bounded:
      // <=120s/turn, only with margin+projected headroom.
      if (contextReset && t > 0 && adaptiveTargetGn && capRate > 0n && ackedCheckpoint) {
        const allowanceMs = Number(adaptiveTargetGn * 1000n / capRate);
        const elapsedMs = Date.now() - (channelDeadlineMs - maxDurationSeconds * 1000);
        const idealStartMs = allowanceMs * t / turns;
        const waitMs = Math.min(120_000, Math.max(0, Math.floor(idealStartMs - elapsedMs)));
        if (waitMs > 5_000 && channelDeadlineMs - Date.now() > TURN_BUDGET_MS + projectedTurnMs + waitMs) {
          console.error(`sdk multi bridge: pacing117 wait_ms=${waitMs} before turn ${t + 1}`);
          await sleepMs(waitMs); pacedMs += waitMs; outerPacedMs = pacedMs;
        }
      }
      // #117 precision final turn: remainder within one full
      // turn -> scale dossier chars to 96% of remainder using
      // turn-1 calibrated chars/token + Gn/token. Genuine
      // dossier truncated at a brief boundary, synthesis tail
      // kept. Never grows the prompt.
      if (contextReset && adaptiveTargetGn && ackedCheckpoint && receipts.length > 0) {
        const remainingGn = adaptiveTargetGn - ackedGn();
        const lastGn = receipts[receipts.length - 1].gN;
        if (remainingGn > 0n && remainingGn <= lastGn * 115n / 100n && gnPerToken && charsPerToken) {
          const wantChars = Math.floor(0.96 * Number(remainingGn) / gnPerToken * charsPerToken);
          const full = prompts[t];
          if (wantChars >= 8_000 && wantChars < full.length) {
            const tail = full.slice(-420);
            let cut = full.lastIndexOf('\n## Brief', wantChars);
            if (cut < 4_000) cut = wantChars;
            prompts[t] = full.slice(0, cut) + '\n\n' + tail;
            outerPrecisionTurn = t + 1;
            console.error(`sdk multi bridge: precision117 turn=${t + 1} chars=${prompts[t].length}/${full.length} remaining_gn=${remainingGn}`);
          }
        }
      }
      // History band (est chars/4): short 16k, long ladder
      // 24k/32k/36k. Trim oldest pairs, keep initial + recent:
      // retained context is re-read every turn, Gn/turn is the
      // regime-B lever (1.0-1.8M Gn/turn on 14B at 32-36k).
      if (contextReset) messages.length = 0; // #99 dossier each turn, no retained history
      while (messages.length > 4 && messages.reduce((a, m) => a + m.content.length / 4, 0) > historyTokens) {
        messages.splice(1, 2);
      }
      messages.push({ role: 'user', content: prompts[t] });
      const request = { version, model, messages: [...messages], max_tokens: maxTokens };
      encodeChatTurnEnvelope(request);
      let receipt;
      const turnStartedMs = Date.now();
      try {
        receipt = await session.chatTurn(request, (turn) => {
          const cumulativeGn = session.aggregateGn() + turn.gN;
          const payable = forceSettlePayable(
            rt.basePerTurn, session.turnsVerified() + 1,
            cumulativeGn, opened.pricePerGn);
          if (payable > maxFlopRaw) {
            throw new Error(`turn tariff exceeds escrow (payable ${payable} > escrow ${maxFlopRaw})`);
          }
          // Regime-B tariff guard: voucher value of cumulative
          // Gn (Gn*2e-8) +2.5% must stay within escrow.
          if (isLong && cumulativeGn * 205n * 100_000_000n > maxFlopRaw) {
            throw new Error(`turn tariff exceeds escrow (cumulativeGn ${cumulativeGn} *2e-8*1.025 > escrow ${escrowFlop})`);
          }
          if (structured) renderDirectChat(turn, request);
        });
      } catch (turnError) {
        messages.pop();
        const msg = turnError instanceof Error ? turnError.message : String(turnError);
        if (!ackedCheckpoint) throw turnError;
        // #117 early-settle post-ack error: acked prefix
        // settles now, no further turns into a failing miner.
        stoppedReason = outerStopped = /tariff exceeds escrow/.test(msg) ? `tariff: ${msg}` : `early_settle_post_ack: ${msg}`;
        console.error(`sdk multi bridge: turn ${t + 1} failed after ${receipts.length} verified turn(s), settling prefix: ${msg}`);
        break;
      }
      receipts.push(receipt);
      const cpNow = session.lastCosignedCheckpoint();
      // Never overwrite with null/older checkpoint (#96).
      if (cpNow && (!ackedCheckpoint || cpNow.throughTurn >= ackedCheckpoint.throughTurn)) ackedCheckpoint = cpNow;
      outerAcked = ackedCheckpoint;
      // Persist acked checkpoint (#104): process death / WS loss
      // at settle must not erase the only copy of finalRoot +
      // agentReceiptSig needed for cooperative/force recovery.
      try {
        if (env.FLOP_DIR && env.SESSION_ATTEMPT_ID && ackedCheckpoint) {
          fs.mkdirSync(path.join(env.FLOP_DIR, 'state'), { recursive: true });
          const cpFile = path.join(env.FLOP_DIR, 'state', `checkpoint-${env.SESSION_ATTEMPT_ID}.json`);
          fs.writeFileSync(cpFile, JSON.stringify({
            channel: channelHex, miner, endpoint, escrow: escrowFlop,
            acked_turns: ackedCheckpoint.throughTurn + 1,
            aggregate_gn: String(ackedCheckpoint.aggregateGn),
            final_root: u8aToHex(ackedCheckpoint.finalRoot),
            payable: String(ackedCheckpoint.payable),
            agent_receipt_sig: u8aToHex(ackedCheckpoint.agentReceiptSig),
            saved_at: new Date().toISOString(),
          }), { mode: 0o600 });
        }
      } catch { /* persistence best effort, settle still runs */ }
      turnLatenciesMs.push(Date.now() - turnStartedMs);
      outerTurnLatenciesMs = turnLatenciesMs;
      lastReply = structured
        ? renderDirectChat(receipt, request).content
        : new TextDecoder().decode(decodeTextTurnOutput(receipt.output));
      messages.push({ role: 'assistant', content: lastReply });
      console.error(`sdk multi bridge: turn ${t + 1}/${turns} verified gN=${receipt.gN} aggregate_gn=${session.aggregateGn()} completion_tokens=${receipt.completionTokens ?? '?'}`);
      // #117 self-calibrate chars/token + Gn/token from the
      // turn-1 receipt (promptTokens/completionTokens).
      if (receipts.length === 1 && receipt.promptTokens) {
        charsPerToken = prompts[0].length / Number(receipt.promptTokens);
        gnPerToken = Number(receipt.gN) / Math.max(1, Number(receipt.promptTokens) + Number(receipt.completionTokens || 0));
        outerCharsPerToken = Math.round(charsPerToken * 1000) / 1000;
        console.error(`sdk multi bridge: calibrate117 chars_per_token=${outerCharsPerToken} gn_per_token=${gnPerToken.toFixed(2)}`);
      }
      // #117 stop at 97.5% of adaptive target (was 100% of
      // fixed TARGET_GN): last-turn overshoot risk into cap/
      // tariff ceiling buys <2.5% voucher.
      const stopTarget = adaptiveTargetGn ?? (targetGn > 0 ? BigInt(Math.floor(targetGn)) : null);
      if (stopTarget && ackedGn() * 1000n >= stopTarget * 975n) {
        stoppedReason = outerStopped = `target_gn_reached: acked_gn=${ackedGn()} >= 97.5% adaptive target ${stopTarget} after ${receipts.length} turns`;
        console.error(`sdk multi bridge: stopping: ${stoppedReason}`);
        break;
      }
    }
    if (!ackedCheckpoint) throw new Error('no acked turns');
    const settlement = await settlePrefix();
    console.log(JSON.stringify({
      reply: lastReply,
      miner,
      channel: channelHex,
      settle_tx: settlement.txHash,
      cooperative: 'cooperative' in settlement && settlement.cooperative,
      force_posted: !!settlement.force_posted,
      settlement_unknown_closed: !!settlement.settlement_unknown_closed,
      channel_state: settlement.channel_state || null,
      acked_turns: ackedCheckpoint ? ackedCheckpoint.throughTurn + 1 : null,
      acked_gn: ackedCheckpoint ? String(ackedCheckpoint.aggregateGn) : null,
      verified_turns: receipts.length,
      turns_requested: turns,
      aggregate_gn: String(ackedGn()),
      per_turn_gn: receipts.map((r) => r.gN.toString()),
      per_turn_completion_tokens: receipts.map((r) => r.completionTokens?.toString() ?? null),
      stopped_reason: stoppedReason, evidence_status: outerEvidenceStatus,
      close_early: closeEarly, close_early_outcome: closeEarlyOutcome, settle_wait_ms: settleWaitMs,
      adaptive_target_gn: outerAdaptiveTargetGn, chars_per_token: outerCharsPerToken,
      precision_turn: outerPrecisionTurn, paced_ms: outerPacedMs, settle_margin_blocks: settleMarginBlocks,
      context_tokens: historyTokens, target_gn: targetGn || null,
      per_turn_latency_ms: turnLatenciesMs,
      avg_turn_latency_ms: turnLatenciesMs.length ? Math.round(turnLatenciesMs.reduce((a, b) => a + b, 0) / turnLatenciesMs.length) : null,
      prompt_sources: promptSources.slice(0, receipts.length),
      prompt_gen_reasons: promptGenReasons.slice(0, receipts.length),
      finish_reason: receipts[receipts.length - 1]?.finishReason,
      completion_tokens: receipts[receipts.length - 1]?.completionTokens?.toString(),
      open_mode: isBare ? 'sdk-multi-bare' : 'sdk-multi',
      open_tip_flop: OPEN_TIP_FLOP, open_era_blocks: OPEN_ERA_BLOCKS,
      max_fee_multiplier: `${sdkMaxMult}x`,
    }));
  } catch (cause) {
    // Recovery: verified prefix force-settles, zero turns refund.
    try {
      if (session && ackedCheckpoint) {
        const { block, channel } = await retry429(() => rt.snapshot(channelId), 'snapshot');
        if (channel?.state === 'Open' && block > channel.openedAt + channel.maxDuration) await refund();
        else if (channel?.state !== 'Closed' && cause?.code !== 'RECONCILIATION_UNKNOWN') {
          const settled = await settlePrefix();
          console.log(JSON.stringify({ reply: '', miner, channel: channelHex, settle_tx: settled.txHash, cooperative: !!settled.cooperative, force_posted: !!settled.force_posted, settlement_unknown_closed: !!settled.settlement_unknown_closed, channel_state: settled.channel_state || null, per_turn_latency_ms: outerTurnLatenciesMs, verified_turns: receipts.length, acked_turns: ackedCheckpoint.throughTurn + 1, acked_gn: String(ackedGn()), aggregate_gn: String(ackedGn()), per_turn_gn: receipts.map((r) => String(r.gN)), stopped_reason: outerStopped, evidence_status: outerEvidenceStatus, open_mode: 'sdk-multi-recovery', open_tip_flop: OPEN_TIP_FLOP, open_era_blocks: OPEN_ERA_BLOCKS, max_fee_multiplier: `${sdkMaxMult}x` }));
          process.exit(0);
        }
      } else {
        await refund();
      }
    } catch (recovery) {
      throw new Error(`direct session failed; on-chain recovery failed (channel ${channelHex}): ${recovery instanceof Error ? recovery.message : recovery}`, { cause });
    }
    throw cause;
  }
} catch (error) {
  const message = error instanceof Error ? error.message : String(error);
  let diagnostics;
  try { diagnostics = sdk.getDirectSessionDiagnostics?.(error); } catch { /* optional */ }
  const chan = channelId ? u8aToHex(channelId) : null;
  console.log(JSON.stringify({
    code: 'SESSION_FAILED',
    message,
    ...(diagnostics ? { diagnostics } : {}),
    prompt_sources: promptSources,
    prompt_gen_reasons: promptGenReasons,
    verified_turns: outerReceipts.length || null,
    turns_requested: turns,
    aggregate_gn: outerAcked ? String(outerAcked.aggregateGn) : null,
    acked_turns: outerAcked ? outerAcked.throughTurn + 1 : null,
    acked_gn: outerAcked ? String(outerAcked.aggregateGn) : null,
    per_turn_gn: outerReceipts.map((r) => String(r.gN)),
    per_turn_latency_ms: outerTurnLatenciesMs,
    cooperative: null,
    stopped_reason: outerStopped, evidence_status: outerEvidenceStatus,
    adaptive_target_gn: outerAdaptiveTargetGn, chars_per_token: outerCharsPerToken,
    precision_turn: outerPrecisionTurn, paced_ms: outerPacedMs, settle_margin_blocks: settleMarginBlocks,
    channel: chan,
    open_tip_flop: OPEN_TIP_FLOP, open_era_blocks: OPEN_ERA_BLOCKS,
    recovery: chan ? 'inspect finalized channel and terminal events before retrying' : 'no channel reported',
  }));
  console.error(message);
  process.exit(!chan && /exceeds ceiling|rpc_429|rpc_failed|no live signed offer/i.test(message) ? 75 : 1);
} finally {
  try { await client?.disconnect(); } catch { /* shutdown best effort */ }
}
