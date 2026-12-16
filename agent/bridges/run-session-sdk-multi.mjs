#!/usr/bin/env node
// run-session-sdk-multi.mjs — multi-turn SDK-direct session for
// FUNDED agents only (17 Dec 2026, user-approved build).
//
// Why a separate bridge: @flop-labs/sdk 0.17.2 runDirectSession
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
//    pricePerGn) <= escrow, else that turn is refused unacked
//    and the verified prefix settles cooperatively.
//  - Deadline-aware stop: a follow-up turn starts only if
//    >525s (255s max text turn + 270s close/DA buffer) remain
//    in the channel lifetime; otherwise settle the prefix.
//  - Any turn error after >=1 verified turn settles the prefix
//    (cooperative, force fallback) instead of stranding escrow;
//    zero verified turns follow the SDK refund path.
//  - One attempt per channel: the daemon counts one attempt for
//    the whole session; this bridge never reopens/retries a turn.
//  - Guards unchanged: escrow <=27 funded-SDK cap, fee <=1.25,
//    fee <=50% escrow, multiplier <=SDK_MAX_MULT (<=100x)
//    re-read fail-closed pre-open (exit 75 = proven no tx),
//    max_tokens 1536/turn, duration 600-1200s.
//
// Env: same contract as run-session-sdk.mjs plus TURNS (2|3)
// and PROMPTS_JSON (JSON array of TURNS prompt strings, env
// only, never argv/logged). PROMPT = first prompt (compat).
// Output: identical JSON shape to the single-turn bridge plus
// verified_turns / aggregate_gn / per_turn_gn / turns_requested
// / stopped_reason. Dry run: --dry-run prints options (prompt
// lengths only) and exits 0, nothing spent/read.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const BASE = path.dirname(fileURLToPath(import.meta.url));
const env = process.env;
const DRY = process.argv.includes('--dry-run') || env.DRY_RUN === '1';
const HARD_MAX_MULT = 100n;
const SCALE = 10n ** 18n;
const TURN_BUDGET_MS = (255 + 270) * 1000; // max text turn + close buffer

function fail(msg, code = 1) {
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
const feeEstimate = Number(env.FEE_ESTIMATE || '0.05');
const feeMax = Number(env.FEE_MAX_FLOP || env.FEE_MAX || '1.0');
const escrowCap = Number(env.ESCROW_CAP_FLOP || '2.5');
const turns = Number(env.TURNS || '0');
let prompts = [];
try { prompts = JSON.parse(env.PROMPTS_JSON || '[]'); } catch { fail('PROMPTS_JSON must be a JSON array of prompt strings'); }
let sdkMaxMult = HARD_MAX_MULT;
if (env.SDK_MAX_MULT) {
  const n = Number(env.SDK_MAX_MULT);
  if (!Number.isFinite(n) || n <= 0 || n > 100) fail(`SDK_MAX_MULT must be in (0,100], got ${env.SDK_MAX_MULT}`);
  sdkMaxMult = BigInt(Math.floor(n));
}
if (!miner || !model || !endpoint) fail('MINER, MODEL and ENDPOINT are required');
if (!endpoint.startsWith('https://')) fail(`ENDPOINT must be an https origin, got: ${endpoint}`);
if (via !== 'offer') fail(`multi-turn is signed-offer only, VIA must be offer, got: ${via}`);
if (!(turns === 2 || turns === 3)) fail(`TURNS must be 2 or 3 for the multi bridge, got ${env.TURNS}`);
if (!Array.isArray(prompts) || prompts.length !== turns || prompts.some((p) => typeof p !== 'string' || !p.trim())) {
  fail(`PROMPTS_JSON must hold exactly ${turns} non-empty prompt strings`);
}
if (env.PROMPT && env.PROMPT !== prompts[0]) fail('PROMPT must equal PROMPTS_JSON[0]');
if (maxTokens !== 1536) fail(`MAX_TOKENS must stay 1536 per turn (hard guard), got ${maxTokens}`);
if (!(maxDurationSeconds >= 600 && maxDurationSeconds <= 1200)) fail(`MAX_DURATION must be 600-1200, got ${maxDurationSeconds}`);
if (!(feeEstimate > 0 && feeEstimate <= feeMax && feeMax <= 1.25)) fail(`fee estimate ${feeEstimate} outside (0, ${feeMax}] with funded-SDK fee_max <= 1.25`);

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
if (feeEstimate > 0.5 * escrowFlop) fail(`fee estimate ${feeEstimate} exceeds 50% of escrow ${escrowFlop} (ratio guard)`);

const indexerUrl = env.FLOP_INDEXER_URL || 'https://mailbox.testnet.flop.network';
if (DRY) {
  console.log(JSON.stringify({
    dry_run: true,
    session_options: {
      miner, model, endpoint, via, rpc, indexerUrl,
      maxFlop: env.MAX_FLOP, maxFlopRaw: maxFlopRaw.toString(),
      maxTokens, maxDurationSeconds, turns,
      promptChars: prompts.map((p) => p.length),
      maxFeeMultiplierRaw: (sdkMaxMult * SCALE).toString(),
      maxFeeMultiplier: `${sdkMaxMult}x`,
      minOfferMaxTurns: turns,
    },
  }, null, 2));
  process.exit(0);
}

const keystorePath = env.KEYSTORE || '';
if (!keystorePath || !fs.existsSync(keystorePath)) fail(`keystore not found at ${keystorePath}`);
const password = env.FLOP_SESSION_PW;
if (!password) fail('keystore password environment variable is unset: FLOP_SESSION_PW');

const nm = env.FLOP_CLI_NODE_MODULES || path.join(BASE, 'cli', 'node_modules');
const cc = (...p) => path.join(nm, '@flop-labs', 'sdk', 'dist', 'compute-channel', ...p);
let sdk, Keyring, cryptoWaitReady, decodeAddress, randomAsU8a, u8aToHex;
let createDirectSessionRuntime, ChannelSession, signOfferAcceptance;
let STRUCTURED, encodeChatTurnEnvelope, u8aEq, decodeTextTurnOutput;
let channelIdV1, forceSettlePayable, renderDirectChat, SessionKey, ready;
try {
  const sdkVer = JSON.parse(fs.readFileSync(path.join(nm, '@flop-labs', 'sdk', 'package.json'), 'utf8')).version;
  if (sdkVer !== '0.17.2') fail(`RUNTIME_INCOMPATIBLE: @flop-labs/sdk ${sdkVer} != 0.17.2 (runtime 1014057) — upgrade CLI to 0.12.2`, 75);
  sdk = await import(path.join(nm, '@flop-labs', 'sdk', 'dist', 'index.js'));
  ({ Keyring } = await import(path.join(nm, '@polkadot', 'keyring', 'index.js')));
  ({ cryptoWaitReady, decodeAddress, randomAsU8a } = await import(path.join(nm, '@polkadot', 'util-crypto', 'index.js')));
  ({ u8aToHex } = await import(path.join(nm, '@polkadot', 'util', 'index.js')));
  ({ createDirectSessionRuntime } = await import(cc('direct-session-chain.js')));
  ({ ChannelSession } = await import(cc('session.js')));
  ({ signOfferAcceptance } = await import(cc('offers.js')));
  ({ STRUCTURED_CHAT_TURN_VERSION: STRUCTURED, encodeChatTurnEnvelope, u8aEq } = await import(cc('protocol.js')));
  ({ decodeTextTurnOutput } = await import(cc('transport-http.js')));
  ({ channelIdV1, forceSettlePayable } = await import(cc('transcript.js')));
  ({ renderDirectChat } = await import(cc('direct-chat.js')));
  ({ SessionKey, ready } = await import(cc('crypto.js')));
} catch (e) {
  if (String(e.message).includes('RUNTIME_INCOMPATIBLE')) throw e;
  fail(`RUNTIME_INCOMPATIBLE: multi-turn SDK deep import failed from ${nm}: ${e.message}`, 75);
}
// Fail closed pre-open if the pinned SDK surface moved.
for (const [name, fn] of Object.entries({
  createDirectSessionRuntime, ChannelSession, signOfferAcceptance,
  encodeChatTurnEnvelope, u8aEq, decodeTextTurnOutput, channelIdV1,
  forceSettlePayable, renderDirectChat, SessionKey, ready,
})) {
  if (typeof fn !== 'function') fail(`RUNTIME_INCOMPATIBLE: SDK deep export ${name} missing (need 0.17.2)`, 75);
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
  for (let attempt = 0; attempt < 3 && !client; attempt++) {
    try {
      client = await sdk.FlopClient.createWithKeypair(rpc, pair, {
        expectedGenesisHash: profile.expectedGenesisHash,
      });
    } catch (e) {
      lastErr = e;
      const msg = e instanceof Error ? e.message : String(e);
      if (fatal.test(msg)) {
        const label = /genesis/i.test(msg) ? 'GENESIS_MISMATCH' : 'RUNTIME_INCOMPATIBLE';
        fail(`${label}: ${msg}`, 75);
      }
      if (attempt < 2) await new Promise((r) => setTimeout(r, [2000, 5000][attempt]));
    }
  }
  if (!client) fail(`RPC connect failed after 3 attempts (pre-open): ${lastErr?.message || lastErr}`, 75);

  let multRaw;
  try {
    const q = client.api?.query?.transactionPayment?.nextFeeMultiplier;
    if (typeof q !== 'function') throw new Error('nextFeeMultiplier query unavailable');
    multRaw = BigInt(String(await q()));
  } catch (e) {
    fail(`fee multiplier unreadable (${e.message}) — refusing pre-open, exceeds ceiling check cannot pass`, 75);
  }
  if (multRaw > sdkMaxMult * SCALE) {
    fail(`direct session open refused: chain fee multiplier ${(Number(multRaw) / 1e18).toFixed(2)}x exceeds ceiling ${sdkMaxMult}x`, 75);
  }
  console.error(`sdk multi bridge: chain fee multiplier ${(Number(multRaw) / 1e18).toFixed(2)}x within ${sdkMaxMult}x ceiling; opening via=offer turns=${turns} escrow=${env.MAX_FLOP}`);

  const options = {
    api: client.api, signer: client.signer, miner, model,
    prompt: prompts[0], maxFlop: maxFlopRaw, maxTokens,
    maxDurationSeconds, via: 'offer', endpoint, headers: {},
    indexerUrl, maxFeeMultiplierRaw: sdkMaxMult * SCALE,
  };
  await ready();
  const rt = await createDirectSessionRuntime(options);
  const identity = await rt.resolveIdentity();
  const structured = await rt.structuredChatOnly(identity);
  const version = structured ? STRUCTURED : 'flop.chat-turn.v1';
  const seed = randomAsU8a(32);
  const key = SessionKey.fromSeed(seed);
  const offers = await rt.offers(identity);
  const signed = offers.find(({ offer }) => !offer.forward
    && sameAccount(offer.miner, miner)
    && u8aEq(offer.modelHash, identity.modelHash) && offer.precision === identity.precision
    && offer.minEscrow <= maxFlopRaw
    && offer.maxTurns >= turns
    && offer.maxDuration >= rt.maxDuration);
  if (!signed) {
    throw new Error(`no live signed offer matches the miner, model, escrow, duration and maxTurns>=${turns}; verify the offer source or wait for fresh terms. No channel was submitted`);
  }
  const accepted = {
    agent: rt.agentAddress, offer: signed.offer, measuredRoot: identity.measuredRoot,
    decodePolicyHash: identity.decodePolicyHash, agentKey: key.publicKey, escrow: maxFlopRaw,
  };
  const open = {
    ...accepted, minerSignature: signed.minerSignature,
    agentSignature: signOfferAcceptance(rt.genesisHash, accepted, key),
  };
  const expectedId = channelIdV1(rt.genesisHash, decodeAddress(rt.agentAddress), decodeAddress(miner), signed.offer.nonce);
  let openedTx;
  try {
    openedTx = await rt.chain.openChannelWithOffer(open);
  } catch (cause) {
    if (cause && cause.name === 'FinalizedTransactionError') throw cause;
    channelId = expectedId;
    throw new Error(`offer open outcome unknown; reconcile this channel at finality before retrying (channel ${u8aToHex(expectedId)})`, { cause });
  }
  channelId = openedTx.channelId;
  const channelHex = u8aToHex(channelId);
  console.error(`sdk multi bridge: channel ${channelHex} opened, offer maxTurns=${signed.offer.maxTurns}`);

  // --- session phase (mirrors runDirectSession) ---
  let session = null;
  const receipts = [];
  let stoppedReason = null;
  const refund = async () => {
    for (;;) {
      const { block, channel } = await rt.snapshot(channelId);
      if (!channel) throw new Error('opened channel disappeared from finalized state');
      if (channel.state === 'Closed') return;
      if (channel.state === 'Open' && block > channel.openedAt + channel.maxDuration) {
        await rt.chain.timeout(channelId);
        return;
      }
      if (!['PendingAck', 'Open'].includes(channel.state)) throw new Error(`cannot refund channel in ${channel.state}`);
      await rt.pause();
    }
  };
  const waitForSettlement = async () => {
    const gn = session.aggregateGn();
    for (;;) {
      const { block, channel } = await rt.snapshot(channelId);
      if (!channel || channel.state !== 'Open') throw new Error('cannot settle without a finalized Open channel');
      const cap = channel.snapshotCap === null || channel.currentCap === null
        ? 0n : channel.snapshotCap < channel.currentCap ? channel.snapshotCap : channel.currentCap;
      if (block > channel.openedAt + channel.maxDuration || (gn > 0n && (cap <= 0n || gn > cap * channel.maxDuration))) {
        await refund();
        throw new Error('channel refunded: verified work cannot settle within its calibrated lifetime');
      }
      const elapsed = block > channel.authoredOpenedAt ? block - channel.authoredOpenedAt : 1n;
      const duration = elapsed < channel.maxDuration ? elapsed : channel.maxDuration;
      if (gn <= cap * duration) return block;
      await rt.pause();
    }
  };
  const settlePrefix = async () => {
    const scanFrom = await waitForSettlement();
    try {
      return await session.closeCooperative(async (claim) => {
        const result = await rt.close(claim, key, scanFrom);
        if (!result) throw new Error('miner has no cooperative chain submitter');
        return result;
      });
    } catch (closeError) {
      if (closeError && typeof closeError === 'object' && 'code' in closeError
        && (closeError.code === 'RECONCILIATION_UNKNOWN' || closeError.code === 'TERMINAL_OUTCOME')) throw closeError;
      const { channel } = await rt.snapshot(channelId);
      if (!channel || channel.state !== 'Open') throw closeError;
      await waitForSettlement();
      return session.close(); // force-settle verified prefix
    }
  };

  try {
    let opened;
    let remainingBlocks;
    const openWaitDeadline = Date.now() + 600_000;
    for (;;) {
      const { block, channel } = await rt.snapshot(channelId);
      if (!channel) throw new Error('opened channel missing from finalized state');
      if (channel.state === 'Open') {
        opened = channel;
        remainingBlocks = opened.openedAt + opened.maxDuration - block;
        break;
      }
      if (channel.state !== 'PendingAck') throw new Error(`unexpected channel state ${channel.state}`);
      if (Date.now() > openWaitDeadline) throw new Error('miner acknowledgement timed out');
      await rt.pause();
    }
    if (!sameAccount(opened.miner, miner) || !u8aEq(opened.agentKey, key.publicKey)
      || !u8aEq(opened.modelHash, identity.modelHash) || !u8aEq(opened.measuredRoot, identity.measuredRoot)
      || !u8aEq(opened.decodePolicyHash, identity.decodePolicyHash) || opened.precision !== identity.precision
      || opened.escrow !== maxFlopRaw) throw new Error('finalized channel identity mismatch');
    if (!u8aEq(signed.offer.enclaveKey, opened.enclaveKey)) throw new Error('offer enclave key mismatch');
    const info = await rt.info(channelId, key);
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
    session = ChannelSession.fromOpenChannel({
      chain: rt.chain, transport, enclaveKey: opened.enclaveKey, agentKey: key,
      measuredRoot: identity.measuredRoot, modelIdentity: advertised,
      maxUnackedGn: info.maxUnackedGn, basePerTurn: rt.basePerTurn,
    }, { channelId, decodePolicyHash: identity.decodePolicyHash, escrow: maxFlopRaw, pricePerGn: opened.pricePerGn });
    await rt.open(channelId, key);

    // Channel wall-clock deadline (openedAt blocks ~ duration secs).
    const channelDeadlineMs = Date.now() + maxDurationSeconds * 1000 * Number(remainingBlocks) / Number(rt.maxDuration);
    const messages = [];
    let lastReply = '';
    for (let t = 0; t < turns; t++) {
      if (t > 0 && channelDeadlineMs - Date.now() <= TURN_BUDGET_MS) {
        stoppedReason = `deadline: ${Math.max(0, Math.round((channelDeadlineMs - Date.now()) / 1000))}s left <= 525s turn+close budget`;
        console.error(`sdk multi bridge: stopping before turn ${t + 1}: ${stoppedReason}`);
        break;
      }
      messages.push({ role: 'user', content: prompts[t] });
      const request = { version, model, messages: [...messages], max_tokens: maxTokens };
      encodeChatTurnEnvelope(request);
      let receipt;
      try {
        receipt = await session.chatTurn(request, (turn) => {
          const payable = forceSettlePayable(
            rt.basePerTurn, session.turnsVerified() + 1,
            session.aggregateGn() + turn.gN, opened.pricePerGn);
          if (payable > maxFlopRaw) {
            throw new Error(`turn tariff exceeds escrow (payable ${payable} > escrow ${maxFlopRaw})`);
          }
          if (structured) renderDirectChat(turn, request);
        });
      } catch (turnError) {
        messages.pop();
        const msg = turnError instanceof Error ? turnError.message : String(turnError);
        if (receipts.length === 0) throw turnError;
        stoppedReason = /tariff exceeds escrow/.test(msg) ? `tariff: ${msg}` : `turn_error: ${msg}`;
        console.error(`sdk multi bridge: turn ${t + 1} failed after ${receipts.length} verified turn(s), settling prefix: ${msg}`);
        break;
      }
      receipts.push(receipt);
      lastReply = structured
        ? renderDirectChat(receipt, request).content
        : new TextDecoder().decode(decodeTextTurnOutput(receipt.output));
      messages.push({ role: 'assistant', content: lastReply });
      console.error(`sdk multi bridge: turn ${t + 1}/${turns} verified gN=${receipt.gN} aggregate_gn=${session.aggregateGn()} completion_tokens=${receipt.completionTokens ?? '?'}`);
    }
    if (receipts.length === 0) throw new Error('no verified turns');
    const settlement = await settlePrefix();
    console.log(JSON.stringify({
      reply: lastReply,
      miner,
      channel: channelHex,
      settle_tx: settlement.txHash,
      cooperative: 'cooperative' in settlement && settlement.cooperative,
      verified_turns: receipts.length,
      turns_requested: turns,
      aggregate_gn: session.aggregateGn().toString(),
      per_turn_gn: receipts.map((r) => r.gN.toString()),
      per_turn_completion_tokens: receipts.map((r) => r.completionTokens?.toString() ?? null),
      stopped_reason: stoppedReason,
      finish_reason: receipts[receipts.length - 1]?.finishReason,
      completion_tokens: receipts[receipts.length - 1]?.completionTokens?.toString(),
      open_mode: 'sdk-multi',
      max_fee_multiplier: `${sdkMaxMult}x`,
    }));
  } catch (cause) {
    // Recovery: verified prefix force-settles, zero turns refund.
    try {
      if (session && session.turnsVerified() > 0) {
        const { block, channel } = await rt.snapshot(channelId);
        if (channel?.state === 'Open' && block > channel.openedAt + channel.maxDuration) await refund();
        else if (channel?.state !== 'Closed') { await waitForSettlement(); await session.close(); }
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
    channel: chan,
    recovery: chan ? 'inspect finalized channel and terminal events before retrying' : 'no channel reported',
  }));
  console.error(message);
  process.exit(!chan && /exceeds ceiling/i.test(message) ? 75 : 1);
} finally {
  try { await client?.disconnect(); } catch { /* shutdown best effort */ }
}
