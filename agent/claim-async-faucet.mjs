#!/usr/bin/env node
// Async faucet claim — persistent-claim pattern (atoms / SDK 0.17).
// One claim pending at a time. Submit signs + POSTs once; a 202
// admission returns a receipt, and later invocations poll ONLY the
// receipt (GET {claimPath}/status, Authorization: Bearer <receipt>)
// until the claim is terminal. The nonce is REUSED on a queue-busy
// refusal and minted fresh only on a definitive refusal.
// Receipt + nonce + status persist in state/faucet_claim.json
// (mode 600, atomic write). The receipt is a bearer credential: it
// is NEVER printed to stdout or logs, and the signature is never
// persisted (a resubmit re-signs the same nonce — qlueid's retry
// loop proved same-nonce + fresh signature works).
import fs from "node:fs";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import path from "node:path";
// BASE resolves from this script's own directory (not a hardcoded
// /opt/flop-agent). FLOP_BASE env still overrides. BUGFIX 12 Dec 2026
// (MISTAKES #50): the old default "/opt/flop-agent" meant ALL 10 agents'
// claim-async wrote to agent-01's state/faucet_claim.json — a shared
// last-writer-wins scratchpad. Agents 02-10 never saw their own queued
// claim (their loops read their OWN state dir), so 7 granted 202s were
// never polled and the agents shot forever; agent-01's file also held
// other agents' nonces, and agent-05 once polled agent-02's receipt as
// its own grant. Resolving from the script dir makes STATE_FILE,
// modPath, keystore default and password fallback all per-agent.
const BASE = process.env.FLOP_BASE || path.dirname(fileURLToPath(import.meta.url));
const STATE_FILE = `${BASE}/state/faucet_claim.json`;
const CLAIM_URL = "https://faucet.flop.network/v1/testnet/agent-claims";
const STATUS_URL = `${CLAIM_URL}/status`;
const modPath = `${BASE}/claim-deps/node_modules`;
function getArg(flag, def = "") { const i = process.argv.indexOf(flag); return (i !== -1 && i + 1 < process.argv.length) ? process.argv[i + 1] : def; }
function getFlag(flag) { return process.argv.includes(flag); }
const mode = getFlag("--status") ? "status" : "submit";
const keystorePath = getArg("--keystore", `${BASE}/keys/agent-01.json`);
const pwEnvName = getArg("--password-env", "FLOP_PW");
const nonceArg = getArg("--nonce", "");
let addr = getArg("--address", "");

const validReceipt = (v) => typeof v === "string" && /^0x[0-9a-f]{32}$/.test(v);
function isoOrNull(v) { if (typeof v !== "string") return null; const t = Date.parse(v); return Number.isFinite(t) ? new Date(t).toISOString() : null; }
function readClaim() { try { const d = JSON.parse(fs.readFileSync(STATE_FILE, "utf8")); return (d && typeof d === "object") ? d : null; } catch { return null; } }
function saveClaim(row) {
  row.updatedAt = new Date().toISOString();
  const tmp = `${STATE_FILE}.tmp-${process.pid}`;
  fs.writeFileSync(tmp, JSON.stringify(row), { mode: 0o600 });
  fs.renameSync(tmp, STATE_FILE);
  try { fs.chmodSync(STATE_FILE, 0o600); } catch {}
}
function clearClaim() { try { fs.unlinkSync(STATE_FILE); } catch {} }
function out(obj) { console.log(JSON.stringify(obj)); }

function curlJson(method, url, bodyObj = null, bearer = "") {
  const args = ["-sS", "-m", method === "GET" ? "15" : "30", "-D", "-", "-X", method, "-H", "Accept: application/json"];
  if (bearer) args.push("-H", `Authorization: Bearer ${bearer}`);
  if (bodyObj !== null) args.push("-H", "Content-Type: application/json", "--data-binary", JSON.stringify(bodyObj));
  args.push(url);
  const raw = execFileSync("curl", args, { encoding: "utf8", env: process.env });
  const sep = raw.includes("\r\n\r\n") ? "\r\n\r\n" : "\n\n";
  const parts = raw.split(sep);
  let hdr = "", body = raw;
  for (let i = 0; i < parts.length - 1; i++) { if (parts[i].startsWith("HTTP/")) { hdr = parts[i]; body = parts.slice(i + 1).join(sep); } }
  const sm = hdr.match(/^HTTP\/\S+\s+(\d+)/m);
  const httpStatus = sm ? Number(sm[1]) : 0;
  const ra = hdr.match(/^retry-after:\s*(.+)$/im);
  let retryAfterHeader = 0;
  if (ra) {
    const v = ra[1].trim();
    if (/^\d+$/.test(v)) retryAfterHeader = Number(v);
    else { const t = Date.parse(v); if (Number.isFinite(t)) retryAfterHeader = Math.max(0, Math.round((t - Date.now()) / 1000)); }
  }
  let data = {};
  try { data = JSON.parse(body.trim()); } catch { data = { raw: body.trim().slice(0, 500) }; }
  return { httpStatus, data, retryAfterHeader };
}

// Parse one faucet response the atoms way (faucet-queue.mjs rules).
// isPoll=true for a receipt status read; savedReceipt is the receipt
// a poll must match. Returns {kind, ...} where kind is one of
// queued | granted | refused | unknown.
function parseOutcome(res, isPoll, savedReceipt) {
  const d = res.data || {};
  const retry = Math.max(res.retryAfterHeader || 0, Number(d.retryAfterSeconds ?? d.details?.retryAfterSeconds ?? 0) || 0);
  const nextEligibleAt = isoOrNull(d.details?.nextEligibleAt);
  const nextFreeAt = isoOrNull(d.details?.nextFreeAt);
  const reasonCode = (typeof d.reason === "string" && /^[a-z][a-z0-9_-]{0,59}$/.test(d.reason)) ? d.reason : undefined;
  const reason = d.reason || d.error || d.message || "";
  // 202 + pending + valid receipt = admitted to the queue.
  if (res.httpStatus === 202 && d.success === false && String(d.status).toLowerCase() === "pending" &&
      validReceipt(d.receipt) && (!isPoll || d.receipt === savedReceipt)) {
    return { kind: "queued", receipt: d.receipt, retryAfterSeconds: retry || 3, nextEligibleAt, nextFreeAt };
  }
  // 200 + success + included/finalized + amount + txHash = grant.
  if (res.httpStatus === 200 && d.success === true &&
      (["included", "finalized"].includes(String(d.status).toLowerCase()) || (!isPoll && d.status == null)) &&
      Number.isSafeInteger(d.amount) && d.amount > 0 && /^0x[0-9a-f]{64}$/i.test(d.txHash || "")) {
    return { kind: "granted", amount: d.amount, txHash: d.txHash, transferStatus: d.status ?? "accepted" };
  }
  // Poll-only: 503 queue busy / 429 keep the receipt, retry later.
  if (isPoll && res.httpStatus === 503 && d.queue === "busy") {
    return { kind: "queued", receipt: savedReceipt, retryAfterSeconds: retry || 3, nextEligibleAt, nextFreeAt, detail: "Status service busy." };
  }
  if (isPoll && res.httpStatus === 429) {
    return { kind: "queued", receipt: savedReceipt, retryAfterSeconds: retry || 3, nextEligibleAt, nextFreeAt, detail: "Status service rate limited." };
  }
  // Definitive refusal (atoms refusal rule, verbatim).
  if (d.success === false && (
      (!isPoll && res.httpStatus >= 400 && res.httpStatus < 500 && res.httpStatus !== 408 && d.reason !== "nonce_reused") ||
      (!isPoll && res.httpStatus >= 500 && ["faucet_busy", "signing_held", "transfer_failed", "transfer_preparation_failed"].includes(d.reason)) ||
      (res.httpStatus === 502 && d.reason === "transfer_failed"))) {
    const reusable = (reasonCode === "faucet_busy" && d.queue === "busy") || reasonCode === "daily_cap";
    return { kind: "refused", reason, reasonCode, queue: d.queue, action: d.action, reusable,
      retryAfterSeconds: retry, nextEligibleAt, nextFreeAt, httpStatus: res.httpStatus };
  }
  return { kind: "unknown", reason, retryAfterSeconds: retry || 15, pause: [401, 403, 404, 410, 202].includes(res.httpStatus) };
}

function nextAtMs(retryAfterSeconds, nextEligibleAt, nextFreeAt) {
  return Math.max(Date.parse(nextEligibleAt) || 0, Date.parse(nextFreeAt) || 0,
    Date.now() + (retryAfterSeconds > 0 ? retryAfterSeconds * 1000 : 0));
}
function iso(ms) { return ms > 0 ? new Date(ms).toISOString() : null; }

try {
  if (mode === "status") {
    // Status-only read: no signing, no keystore touch.
    const claim = readClaim();
    if (!claim || !validReceipt(claim.receipt)) {
      out({ ok: false, status: 0, reason: "no_pending_claim", retry_after_seconds: 0, claim_status: "none", reusable: false, next_eligible_at: "", next_free_at: "" });
      process.exit(0);
    }
    const pollUrl = claim.receiptUrl || STATUS_URL;
    const res = curlJson("GET", pollUrl, null, claim.receipt);
    const r = parseOutcome(res, true, claim.receipt);
    if (r.kind === "granted") {
      clearClaim();
      out({ ok: true, status: 200, reason: "grant", amount: r.amount, txHash: r.txHash, retry_after_seconds: 0, claim_status: "finalized", reusable: false, next_eligible_at: "", next_free_at: "" });
    } else if (r.kind === "queued") {
      saveClaim({ ...claim, status: "queued", receipt: r.receipt || claim.receipt, retryAfterSeconds: r.retryAfterSeconds,
        nextEligibleAt: r.nextEligibleAt, nextFreeAt: r.nextFreeAt, nextAt: iso(nextAtMs(r.retryAfterSeconds, r.nextEligibleAt, r.nextFreeAt)) });
      out({ ok: false, status: res.httpStatus, reason: "pending", retry_after_seconds: r.retryAfterSeconds, claim_status: "queued", reusable: false, next_eligible_at: r.nextEligibleAt || "", next_free_at: r.nextFreeAt || "" });
    } else if (r.kind === "refused") {
      saveClaim({ ...claim, status: "refused", reason: r.reason, reasonCode: r.reasonCode, queue: r.queue, action: r.action,
        reusable: r.reusable, httpStatus: r.httpStatus, retryAfterSeconds: r.retryAfterSeconds,
        nextEligibleAt: r.nextEligibleAt, nextFreeAt: r.nextFreeAt, nextAt: iso(nextAtMs(r.retryAfterSeconds, r.nextEligibleAt, r.nextFreeAt)) });
      out({ ok: false, status: res.httpStatus, reason: r.reason, reasonCode: r.reasonCode, retry_after_seconds: r.retryAfterSeconds, claim_status: "refused", reusable: r.reusable, next_eligible_at: r.nextEligibleAt || "", next_free_at: r.nextFreeAt || "" });
    } else {
      saveClaim({ ...claim, nextAt: iso(nextAtMs(r.retryAfterSeconds, null, null)) });
      out({ ok: false, status: res.httpStatus, reason: r.reason || "unknown", retry_after_seconds: r.retryAfterSeconds, claim_status: "unknown", reusable: false, next_eligible_at: "", next_free_at: "" });
    }
    process.exit(0);
  }

  // ---- submit: sign + POST once. No long poll here; the loop polls
  // the receipt on later cycles (--status). ----
  const nonce = nonceArg || String(Date.now());
  const ks = JSON.parse(fs.readFileSync(keystorePath, "utf8"));
  if (!addr) addr = ks.address || "";
  if (!addr) { out({ ok: false, status: 0, reason: "missing_address", retry_after_seconds: 0, claim_status: "none", reusable: false, next_eligible_at: "", next_free_at: "" }); process.exit(1); }
  let pw = process.env[pwEnvName] || "";
  if (!pw && fs.existsSync(`${BASE}/keys/.password`)) pw = fs.readFileSync(`${BASE}/keys/.password`, "utf8").trim();
  const { Keyring } = await import(`${modPath}/@polkadot/keyring/index.js`);
  const { cryptoWaitReady } = await import(`${modPath}/@polkadot/util-crypto/index.js`);
  await cryptoWaitReady();
  const keyring = new Keyring({ type: "ed25519", ss58Format: 42 });
  const pair = keyring.addFromJson(ks);
  pair.unlock(pw);
  const msg = `flop-faucet-agent/v1|0x918abd58fb16306b30ef3886514cfaebffecb4de43e82b6f8ec4795c43cfd800|${addr}|${nonce}`;
  const sig = "0x" + Buffer.from(pair.sign(msg)).toString("hex");
  const res = curlJson("POST", CLAIM_URL, { address: addr, nonce, signature: sig, async: true });
  const r = parseOutcome(res, false, "");
  const d = res.data || {};
  if (r.kind === "queued") {
    const receiptUrl = d.receiptUrl || d.receipt_url || d.statusUrl || d.status_url || d.pollUrl || d.poll_url || "";
    saveClaim({ address: addr, nonce, receipt: r.receipt, receiptUrl, status: "queued", reason: "pending",
      retryAfterSeconds: r.retryAfterSeconds, nextEligibleAt: r.nextEligibleAt, nextFreeAt: r.nextFreeAt,
      nextAt: iso(nextAtMs(r.retryAfterSeconds, r.nextEligibleAt, r.nextFreeAt)), submittedAt: new Date().toISOString() });
    out({ ok: false, status: 202, reason: "pending", retry_after_seconds: r.retryAfterSeconds, claim_status: "queued", reusable: false, next_eligible_at: r.nextEligibleAt || "", next_free_at: r.nextFreeAt || "" });
  } else if (r.kind === "granted") {
    clearClaim();
    out({ ok: true, status: 200, reason: "grant", amount: r.amount, txHash: r.txHash, retry_after_seconds: 0, claim_status: "finalized", reusable: false, next_eligible_at: "", next_free_at: "" });
  } else if (r.kind === "refused") {
    saveClaim({ address: addr, nonce, status: "refused", reason: r.reason, reasonCode: r.reasonCode, queue: r.queue,
      action: r.action, reusable: r.reusable, httpStatus: r.httpStatus, retryAfterSeconds: r.retryAfterSeconds,
      nextEligibleAt: r.nextEligibleAt, nextFreeAt: r.nextFreeAt,
      nextAt: iso(nextAtMs(r.retryAfterSeconds, r.nextEligibleAt, r.nextFreeAt)), submittedAt: new Date().toISOString() });
    out({ ok: false, status: res.httpStatus, reason: r.reason, reasonCode: r.reasonCode, retry_after_seconds: r.retryAfterSeconds, claim_status: "refused", reusable: r.reusable, next_eligible_at: r.nextEligibleAt || "", next_free_at: r.nextFreeAt || "" });
  } else {
    // Unknown outcome: keep the nonce (atoms rule) so the loop retries
    // the same nonce instead of minting a fresh one.
    saveClaim({ address: addr, nonce, status: "unknown", reason: r.reason || "unknown", retryAfterSeconds: r.retryAfterSeconds,
      nextAt: iso(nextAtMs(r.retryAfterSeconds, null, null)), submittedAt: new Date().toISOString() });
    out({ ok: false, status: res.httpStatus, reason: r.reason || "unknown", retry_after_seconds: r.retryAfterSeconds, claim_status: "unknown", reusable: false, next_eligible_at: "", next_free_at: "" });
  }
} catch (err) {
  // Never include err.message: execFileSync embeds the full curl command
  // line in it, including the Authorization: Bearer <receipt> header and
  // the --data-binary signature. Only the short error code is safe to
  // report (e.g. ENOENT/ETIMEDOUT); the receipt must never reach a log.
  const code = String(err?.code || "curl_error").replace(/[^A-Za-z0-9_]/g, "").slice(0, 32) || "curl_error";
  out({ ok: false, status: 0, reason: "transport_error_" + code, retry_after_seconds: 0, claim_status: "unknown", reusable: false, next_eligible_at: "", next_free_at: "" });
  process.exit(1);
}
