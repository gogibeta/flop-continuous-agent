#!/usr/bin/env node
// Async faucet claim — persistent-claim pattern.
//
// One claim is pending at a time. The nonce is persisted BEFORE the POST,
// so a transport failure cannot orphan an accepted claim or cause the
// loop to mint a higher nonce for an unknown outcome. A 202/queued
// response returns a receipt; later invocations poll only that receipt.
// The receipt is a bearer credential: it is never printed. The signature
// is never persisted; a resubmit re-signs the same nonce when required.
//
// Response rules (kvzuobai 13 Dec 2026 + official FLOP docs/CLI notes):
//   * faucet_busy + queue:"busy"  -> wait Retry-After, resend unchanged
//     (same nonce; faucet-loop also keeps the same egress).
//   * faucet_busy without busy    -> wait retryAfterSeconds, higher nonce.
//   * daily_cap / agent_daily_cap -> wait nextFreeAt/nextEligibleAt,
//     keep the same nonce.
//   * ip_daily_budget / ip_range_daily_budget (3 grants/day/IP,
//     20/day/range, 10s cooldown, verified 17 Dec) -> park same
//     nonce + same egress until nextFreeAt; NEVER rotate proxies to
//     evade the cap (daemon post_shot keeps sticky egress).
//   * 429                         -> wait Retry-After, keep the same nonce;
//     only ip_* reasons justify changing egress (handled by faucet-loop).
//   * nonce_reused                -> terminal; mint a higher nonce.
//   * agent_spend_missing         -> terminal for this claim; no refill
//     until a settled spend clears the gate, so back off.
//   * transfer_failed             -> terminal; higher nonce.
//   * unknown 5xx/transport       -> preserve nonce/receipt and retry.
//
// BASE resolves from this script's own directory. The old hardcoded
// /opt/flop-agent default made every fleet agent share agent-01's claim
// file (MISTAKES #50); per-agent resolution is a hard invariant.
import fs from "node:fs";
import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import path from "node:path";

const BASE = process.env.FLOP_BASE || path.dirname(fileURLToPath(import.meta.url));
const STATE_FILE = `${BASE}/state/faucet_claim.json`;
const LOCK_FILE = `${BASE}/state/faucet_claim.lock`;
const CLAIM_URL = "https://faucet.flop.network/v1/testnet/agent-claims";
const STATUS_URL = `${CLAIM_URL}/status`;
const GENESIS_HASH = "0x0000000000000000000000000000000000000000000000000000000000000000";
const modPath = `${BASE}/claim-deps/node_modules`;

function getArg(flag, def = "") {
  const i = process.argv.indexOf(flag);
  return i !== -1 && i + 1 < process.argv.length ? process.argv[i + 1] : def;
}
function getFlag(flag) { return process.argv.includes(flag); }

const mode = getFlag("--status") ? "status" : "submit";
let keystorePath = getArg("--keystore", "");
if (!keystorePath) {
  try {
    const files = fs.readdirSync(`${BASE}/keys`).filter((f) => /^agent-.*\.json$/.test(f)).sort();
    keystorePath = files.length === 1 ? `${BASE}/keys/${files[0]}` : `${BASE}/keys/agent-01.json`;
  } catch {
    keystorePath = `${BASE}/keys/agent-01.json`;
  }
}
const pwEnvName = getArg("--password-env", "FLOP_PW");
const nonceArg = getArg("--nonce", "");
let addr = getArg("--address", "");

const validReceipt = (v) =>
  typeof v === "string" && v.length >= 8 && v.length <= 256 && !/\s/.test(v);

function isoOrNull(v) {
  if (typeof v === "number" && Number.isFinite(v)) {
    const ms = v > 1e12 ? v : v * 1000;
    return new Date(ms).toISOString();
  }
  if (typeof v !== "string" || !v.trim()) return null;
  const t = Date.parse(v);
  return Number.isFinite(t) ? new Date(t).toISOString() : null;
}

function readClaim() {
  try {
    const d = JSON.parse(fs.readFileSync(STATE_FILE, "utf8"));
    return d && typeof d === "object" && !Array.isArray(d) ? d : null;
  } catch {
    return null;
  }
}

function saveClaim(row) {
  fs.mkdirSync(path.dirname(STATE_FILE), { recursive: true });
  const clean = { ...row, updatedAt: new Date().toISOString() };
  const tmp = `${STATE_FILE}.tmp-${process.pid}`;
  fs.writeFileSync(tmp, JSON.stringify(clean), { mode: 0o600 });
  fs.renameSync(tmp, STATE_FILE);
  try { fs.chmodSync(STATE_FILE, 0o600); } catch {}
}

function clearClaim() {
  try { fs.unlinkSync(STATE_FILE); } catch {}
}

function out(obj) { console.log(JSON.stringify(obj)); }

function sleepSync(ms) {
  try { Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms); }
  catch { /* lock wait is best-effort */ }
}

let lockFd = null;
let lockOwned = false;
function acquireLock() {
  fs.mkdirSync(path.dirname(LOCK_FILE), { recursive: true });
  const deadline = Date.now() + 10000;
  while (Date.now() < deadline) {
    try {
      lockFd = fs.openSync(LOCK_FILE, "wx", 0o600);
      lockOwned = true;
      fs.writeFileSync(lockFd, String(process.pid));
      return true;
    } catch (e) {
      if (e?.code !== "EEXIST") return false;
      try {
        const age = Date.now() - fs.statSync(LOCK_FILE).mtimeMs;
        if (age > 180000) { fs.unlinkSync(LOCK_FILE); continue; }
      } catch {}
      sleepSync(100);
    }
  }
  return false;
}

function releaseLock() {
  if (!lockOwned) return;
  lockOwned = false;
  if (lockFd !== null) {
    try { fs.closeSync(lockFd); } catch {}
    lockFd = null;
  }
  try { fs.unlinkSync(LOCK_FILE); } catch {}
}
// process.exit() does not unwind try/finally; the exit handler is the
// guarantee that an early exit cannot leave a stale claim lock behind.
process.on("exit", releaseLock);

function curlJson(method, url, bodyObj = null, bearer = "") {
  const args = [
    "-sS", "-m", method === "GET" ? "15" : "30", "-D", "-",
    "-X", method, "-H", "Accept: application/json",
  ];
  if (bearer) args.push("-H", `Authorization: Bearer ${bearer}`);
  if (bodyObj !== null) {
    args.push("-H", "Content-Type: application/json", "--data-binary", JSON.stringify(bodyObj));
  }
  args.push(url);
  const raw = execFileSync("curl", args, { encoding: "utf8", env: process.env });
  const sep = raw.includes("\r\n\r\n") ? "\r\n\r\n" : "\n\n";
  const parts = raw.split(sep);
  let hdr = "";
  let body = raw;
  for (let i = 0; i < parts.length - 1; i++) {
    if (parts[i].startsWith("HTTP/")) {
      hdr = parts[i];
      body = parts.slice(i + 1).join(sep);
    }
  }
  const sm = hdr.match(/^HTTP\/\S+\s+(\d+)/m);
  const httpStatus = sm ? Number(sm[1]) : 0;
  const ra = hdr.match(/^retry-after:\s*(.+)$/im);
  let retryAfterHeader = 0;
  if (ra) {
    const v = ra[1].trim();
    if (/^\d+$/.test(v)) retryAfterHeader = Number(v);
    else {
      const t = Date.parse(v);
      if (Number.isFinite(t)) retryAfterHeader = Math.max(0, Math.round((t - Date.now()) / 1000));
    }
  }
  let data = {};
  try { data = JSON.parse(body.trim()); }
  catch { data = { raw: body.trim().slice(0, 500) }; }
  if (!data || typeof data !== "object" || Array.isArray(data)) data = { value: data };
  return { httpStatus, data, retryAfterHeader };
}

function firstDefined(...vals) {
  for (const v of vals) if (v !== undefined && v !== null && v !== "") return v;
  return undefined;
}

function normalizeReason(v) {
  if (typeof v !== "string") return "";
  const s = v.trim().toLowerCase().replace(/[\s-]+/g, "_");
  return /^[a-z][a-z0-9_]{0,79}$/.test(s) ? s : "";
}

function amountFlop(v) {
  const n = typeof v === "string" ? Number(v) : v;
  if (typeof n !== "number" || !Number.isFinite(n) || n <= 0) return null;
  // The faucet has returned both FLOP-denominated amounts and planck-like
  // integers in different shapes. Anything implausibly large for a grant
  // is planck (1 FLOP = 1e18 planck).
  return n > 10000 ? n / 1e18 : n;
}

function parseOutcome(res, isPoll, savedReceipt) {
  const d = res.data || {};
  const details = d.details && typeof d.details === "object" ? d.details : {};
  const errorObj = d.error && typeof d.error === "object" ? d.error : {};
  const retryRaw = firstDefined(
    d.retryAfterSeconds, d.retry_after_seconds, d.retryAfter, d.retry_after,
    details.retryAfterSeconds, details.retry_after_seconds,
    details.retryAfter, details.retry_after,
    errorObj.retryAfterSeconds, errorObj.retry_after_seconds,
  );
  let retry = Math.max(res.retryAfterHeader || 0, Number(retryRaw) || 0);
  const nextEligibleAt = isoOrNull(firstDefined(
    d.nextEligibleAt, d.next_eligible_at, details.nextEligibleAt,
    details.next_eligible_at, errorObj.nextEligibleAt, errorObj.next_eligible_at,
  ));
  const nextFreeAt = isoOrNull(firstDefined(
    d.nextFreeAt, d.next_free_at, details.nextFreeAt, details.next_free_at,
    errorObj.nextFreeAt, errorObj.next_free_at,
  ));
  const reasonCode = normalizeReason(firstDefined(
    d.reasonCode, d.reason_code, d.reason, d.code,
    details.reasonCode, details.reason_code, details.reason, details.code,
    errorObj.reasonCode, errorObj.reason_code, errorObj.reason, errorObj.code,
    typeof d.error === "string" ? d.error : undefined,
  ));
  const reason = reasonCode || "unknown";
  const queue = firstDefined(d.queue, details.queue, errorObj.queue);
  const action = firstDefined(d.action, details.action, errorObj.action);
  const status = String(firstDefined(d.status, d.state, details.status, "")).toLowerCase();
  const receipt = firstDefined(d.receipt, d.receiptToken, d.receipt_token, details.receipt);
  const amount = amountFlop(firstDefined(d.amount, d.amountFlop, d.grantFlop, details.amount));
  const txHash = firstDefined(d.txHash, d.tx_hash, d.hash, details.txHash, details.tx_hash);

  const base = {
    reason, reasonCode: reasonCode || undefined, queue, action,
    retryAfterSeconds: retry, nextEligibleAt, nextFreeAt,
    httpStatus: res.httpStatus,
  };

  // Queued: 202, an explicit queued/pending status, or already_queued.
  // Do not require success===false; the receipt is the admission proof.
  if (validReceipt(receipt) &&
      (res.httpStatus === 202 || ["queued", "pending"].includes(status) ||
       reasonCode === "already_queued")) {
    return { ...base, kind: "queued", receipt, retryAfterSeconds: retry || 30 };
  }
  if (isPoll && validReceipt(savedReceipt) &&
      (["queued", "pending"].includes(status) || reasonCode === "already_queued")) {
    return { ...base, kind: "queued", receipt: savedReceipt, retryAfterSeconds: retry || 30 };
  }

  // Granted: success or an included/finalized status on HTTP 200. Amount
  // and txHash shapes vary; faucet-loop verifies the balance delta.
  if (res.httpStatus === 200 &&
      (d.success === true || ["included", "finalized", "finalised", "grant", "granted", "paid"].includes(status))) {
    return {
      ...base, kind: "granted", amount,
      txHash: typeof txHash === "string" ? txHash : undefined,
      transferStatus: status || "accepted", retryAfterSeconds: 0,
    };
  }

  // A poll that is rate-limited or edge-busy keeps its receipt.
  if (isPoll && validReceipt(savedReceipt) &&
      (res.httpStatus === 429 || (res.httpStatus === 503 && queue === "busy"))) {
    return { ...base, kind: "queued", receipt: savedReceipt, retryAfterSeconds: retry || 30 };
  }

  const reusable =
    (reasonCode === "faucet_busy" && queue === "busy") ||
    reasonCode === "daily_cap" ||
    reasonCode === "agent_daily_cap" ||
    res.httpStatus === 429 ||
    ["ip_cooldown", "ip_range_cooldown", "ip_funded", "addr_rate_limit",
     "ip_daily_budget", "ip_range_daily_budget"].includes(reasonCode);

  const terminalReasons = new Set([
    "agent_spend_missing", "daily_cap", "agent_daily_cap",
    "ip_daily_budget", "ip_range_daily_budget", "nonce_reused",
    "transfer_failed", "invalid_signature", "signature_invalid",
    "invalid_address", "address_invalid", "not_eligible", "ineligible",
  ]);
  const isTerminal =
    terminalReasons.has(reasonCode) ||
    (reasonCode === "faucet_busy" && queue !== "busy") ||
    (reasonCode === "faucet_busy" && queue === "busy") ||
    res.httpStatus === 429 ||
    (res.httpStatus >= 400 && res.httpStatus < 500 && res.httpStatus !== 408) ||
    (res.httpStatus === 502 && reasonCode === "transfer_failed");

  if (isTerminal) {
    if (!retry) {
      if (reasonCode === "agent_spend_missing") retry = 300;
      else if (reasonCode === "agent_daily_cap") retry = nextEligibleAt ? 30 : 3600;
      else if (reasonCode === "daily_cap") retry = nextFreeAt ? 30 : 300;
      else if (reasonCode === "ip_daily_budget" || reasonCode === "ip_range_daily_budget")
        retry = (nextFreeAt || nextEligibleAt) ? 30 : 3600;
      else if (res.httpStatus === 401) retry = 3600;
      else if (res.httpStatus === 429) retry = 60;
      else retry = 30;
    }
    return { ...base, kind: "refused", reusable, retryAfterSeconds: retry };
  }

  // Unknown/non-terminal: preserve nonce and receipt. This covers
  // signing_held, transfer_preparation_failed, indexer_unavailable,
  // low_balance, edge 5xx without a definitive reason, and 202 without
  // a usable receipt. If the nonce was in fact consumed, the next
  // response should be nonce_reused, which is terminal above.
  if (!retry) {
    if (reasonCode === "low_balance") retry = 300;
    else if (["signing_held", "transfer_preparation_failed", "indexer_unavailable"].includes(reasonCode)) retry = 60;
    else retry = 30;
  }
  return {
    ...base, kind: "unknown", reusable: true, retryAfterSeconds: retry,
    receipt: validReceipt(receipt) ? receipt : undefined,
  };
}

function nextAtMs(retryAfterSeconds, nextEligibleAt, nextFreeAt) {
  return Math.max(
    Date.parse(nextEligibleAt || "") || 0,
    Date.parse(nextFreeAt || "") || 0,
    Date.now() + (retryAfterSeconds > 0 ? retryAfterSeconds * 1000 : 0),
  );
}
function iso(ms) { return ms > 0 ? new Date(ms).toISOString() : null; }

function validStatusUrl(v) {
  try {
    const u = new URL(v);
    if (u.protocol !== "https:" || u.hostname !== "faucet.flop.network") return STATUS_URL;
    if (u.pathname !== "/v1/testnet/agent-claims/status") return STATUS_URL;
    return u.toString();
  } catch {
    return STATUS_URL;
  }
}

// Shadow-mode hash compare (Phase 2): when FLOP_EMIT_SIG_HASH=1 the
// public outcome also carries sha256(sig bytes) + sha256(msg bytes) so
// the Rust daemon can prove its native signature is byte-identical.
// The signature itself is never printed; hashes only, env-gated.
let shadowHashes = {};
function publicOutcome(r, claimStatus) {
  return {
    ...shadowHashes,
    ok: r.kind === "granted",
    status: r.kind === "granted" ? 200 : (r.httpStatus || 0),
    reason: r.kind === "granted" ? "grant" : (r.reason || "unknown"),
    reasonCode: r.reasonCode || "",
    queue: r.queue || "",
    action: r.action || "",
    amount_flop: r.amount ?? "",
    retry_after_seconds: r.retryAfterSeconds || 0,
    claim_status: claimStatus,
    reusable: r.reusable === true,
    next_eligible_at: r.nextEligibleAt || "",
    next_free_at: r.nextFreeAt || "",
  };
}

let submittedNonce = "";
let submittedAddress = "";

try {
  if (!acquireLock()) {
    out({
      ok: false, status: 0, reason: "claim_lock_busy", reasonCode: "claim_lock_busy",
      queue: "", action: "", amount_flop: "", retry_after_seconds: 30,
      claim_status: "unknown", reusable: true, next_eligible_at: "", next_free_at: "",
    });
    process.exit(0);
  }

  if (mode === "status") {
    const claim = readClaim();
    if (!claim || !validReceipt(claim.receipt)) {
      if (claim && claim.status === "queued") {
        const row = { ...claim, status: "refused", reason: "receipt_invalid",
          reasonCode: "receipt_invalid", reusable: false,
          retryAfterSeconds: 30, nextAt: iso(Date.now() + 30000) };
        delete row.receipt;
        delete row.receiptUrl;
        saveClaim(row);
      }
      out({
        ok: false, status: 0, reason: "no_pending_claim", reasonCode: "no_pending_claim",
        queue: "", action: "", amount_flop: "", retry_after_seconds: 0,
        claim_status: "none", reusable: false, next_eligible_at: "", next_free_at: "",
      });
      process.exit(0);
    }
    const pollUrl = validStatusUrl(claim.receiptUrl || STATUS_URL);
    const res = curlJson("GET", pollUrl, null, claim.receipt);
    const r = parseOutcome(res, true, claim.receipt);
    if (r.kind === "granted") {
      clearClaim();
      out(publicOutcome(r, "finalized"));
    } else if (r.kind === "queued") {
      saveClaim({
        ...claim, status: "queued", receipt: r.receipt || claim.receipt,
        receiptUrl: pollUrl, retryAfterSeconds: r.retryAfterSeconds,
        nextEligibleAt: r.nextEligibleAt, nextFreeAt: r.nextFreeAt,
        nextAt: iso(nextAtMs(r.retryAfterSeconds, r.nextEligibleAt, r.nextFreeAt)),
      });
      out({ ...publicOutcome(r, "queued"), reason: "pending", reasonCode: "pending" });
    } else if (r.kind === "refused") {
      const row = {
        ...claim, status: "refused", reason: r.reason, reasonCode: r.reasonCode,
        queue: r.queue, action: r.action, reusable: r.reusable,
        httpStatus: r.httpStatus, retryAfterSeconds: r.retryAfterSeconds,
        nextEligibleAt: r.nextEligibleAt, nextFreeAt: r.nextFreeAt,
        nextAt: iso(nextAtMs(r.retryAfterSeconds, r.nextEligibleAt, r.nextFreeAt)),
      };
      delete row.receipt;
      delete row.receiptUrl;
      saveClaim(row);
      out(publicOutcome(r, "refused"));
    } else {
      saveClaim({
        ...claim, status: "queued",
        retryAfterSeconds: r.retryAfterSeconds,
        nextAt: iso(nextAtMs(r.retryAfterSeconds, r.nextEligibleAt, r.nextFreeAt)),
      });
      out(publicOutcome(r, "unknown"));
    }
    process.exit(0);
  }

  // ---- submit ----
  const existing = readClaim();
  const ks = JSON.parse(fs.readFileSync(keystorePath, "utf8"));
  if (!addr) addr = ks.address || "";
  if (!addr) {
    out({
      ok: false, status: 0, reason: "missing_address", reasonCode: "missing_address",
      queue: "", action: "", amount_flop: "", retry_after_seconds: 0,
      claim_status: "none", reusable: false, next_eligible_at: "", next_free_at: "",
    });
    process.exit(1);
  }
  submittedAddress = addr;

  if (existing?.address && existing.address !== addr) {
    out({
      ok: false, status: 0, reason: "claim_address_mismatch",
      reasonCode: "claim_address_mismatch", queue: "", action: "", amount_flop: "",
      retry_after_seconds: 300, claim_status: "unknown", reusable: true,
      next_eligible_at: "", next_free_at: "",
    });
    process.exit(0);
  }

  // Never overwrite a queued receipt with a fresh submit.
  if (existing?.status === "queued" && validReceipt(existing.receipt)) {
    out({
      ok: false, status: 202, reason: "pending", reasonCode: "pending",
      queue: "", action: "", amount_flop: "",
      retry_after_seconds: existing.retryAfterSeconds || 30,
      claim_status: "queued", reusable: false,
      next_eligible_at: existing.nextEligibleAt || "",
      next_free_at: existing.nextFreeAt || "",
    });
    process.exit(0);
  }

  let nonce = nonceArg || String(Date.now());
  const mustReuseExisting =
    existing?.nonce &&
    (existing.status === "unknown" || existing.status === "submitted_unknown" ||
     (existing.status === "refused" && existing.reusable === true));
  if (mustReuseExisting) nonce = String(existing.nonce);
  submittedNonce = nonce;

  // Persist before POST. If curl times out after the faucet accepted the
  // claim, the loop will retry/poll this exact nonce instead of minting
  // a higher one and orphaning the accepted claim.
  saveClaim({
    address: addr, nonce, status: "submitted_unknown",
    reason: "submitted_unknown", reasonCode: "submitted_unknown",
    reusable: true, retryAfterSeconds: 30,
    submittedAt: existing?.submittedAt || new Date().toISOString(),
    nextAt: iso(Date.now() + 30000),
  });

  let pw = process.env[pwEnvName] || "";
  if (!pw && fs.existsSync(`${BASE}/keys/.password`)) {
    pw = fs.readFileSync(`${BASE}/keys/.password`, "utf8").trim();
  }
  const { Keyring } = await import(`${modPath}/@polkadot/keyring/index.js`);
  const { cryptoWaitReady } = await import(`${modPath}/@polkadot/util-crypto/index.js`);
  await cryptoWaitReady();
  const keyring = new Keyring({ type: "ed25519", ss58Format: 42 });
  const pair = keyring.addFromJson(ks);
  pair.unlock(pw);
  if (pair.address && pair.address !== addr) {
    // The keystore is authoritative; do not sign for a different address.
    saveClaim({
      address: addr, nonce, status: "refused", reason: "keystore_address_mismatch",
      reasonCode: "keystore_address_mismatch", reusable: false,
      retryAfterSeconds: 3600, nextAt: iso(Date.now() + 3600000),
      submittedAt: new Date().toISOString(),
    });
    out({
      ok: false, status: 0, reason: "keystore_address_mismatch",
      reasonCode: "keystore_address_mismatch", queue: "", action: "", amount_flop: "",
      retry_after_seconds: 3600, claim_status: "refused", reusable: false,
      next_eligible_at: "", next_free_at: "",
    });
    process.exit(1);
  }
  const msg = `flop-faucet-agent/v1|${GENESIS_HASH}|${addr}|${nonce}`;
  const sigBytes = Buffer.from(pair.sign(msg));
  const sig = "0x" + sigBytes.toString("hex");
  if (process.env.FLOP_EMIT_SIG_HASH === "1") {
    shadowHashes = {
      sig_hash: createHash("sha256").update(sigBytes).digest("hex"),
      msg_hash: createHash("sha256").update(msg, "utf8").digest("hex"),
    };
  }
  const res = curlJson("POST", CLAIM_URL, { address: addr, nonce, signature: sig, async: true });
  const r = parseOutcome(res, false, "");
  const d = res.data || {};

  if (r.kind === "queued") {
    const receiptUrl = validStatusUrl(
      d.receiptUrl || d.receipt_url || d.statusUrl || d.status_url ||
      d.pollUrl || d.poll_url || STATUS_URL,
    );
    saveClaim({
      address: addr, nonce, receipt: r.receipt, receiptUrl,
      status: "queued", reason: "pending", reasonCode: "pending",
      retryAfterSeconds: r.retryAfterSeconds,
      nextEligibleAt: r.nextEligibleAt, nextFreeAt: r.nextFreeAt,
      nextAt: iso(nextAtMs(r.retryAfterSeconds, r.nextEligibleAt, r.nextFreeAt)),
      submittedAt: new Date().toISOString(),
    });
    out({ ...publicOutcome(r, "queued"), status: 202, reason: "pending", reasonCode: "pending" });
  } else if (r.kind === "granted") {
    clearClaim();
    out(publicOutcome(r, "finalized"));
  } else if (r.kind === "refused") {
    saveClaim({
      address: addr, nonce, status: "refused", reason: r.reason,
      reasonCode: r.reasonCode, queue: r.queue, action: r.action,
      reusable: r.reusable, httpStatus: r.httpStatus,
      retryAfterSeconds: r.retryAfterSeconds,
      nextEligibleAt: r.nextEligibleAt, nextFreeAt: r.nextFreeAt,
      nextAt: iso(nextAtMs(r.retryAfterSeconds, r.nextEligibleAt, r.nextFreeAt)),
      submittedAt: new Date().toISOString(),
    });
    out(publicOutcome(r, "refused"));
  } else {
    const row = {
      address: addr, nonce, status: r.receipt ? "queued" : "unknown",
      reason: r.reason || "unknown", reasonCode: r.reasonCode,
      queue: r.queue, action: r.action, reusable: true,
      httpStatus: r.httpStatus, retryAfterSeconds: r.retryAfterSeconds,
      nextEligibleAt: r.nextEligibleAt, nextFreeAt: r.nextFreeAt,
      nextAt: iso(nextAtMs(r.retryAfterSeconds, r.nextEligibleAt, r.nextFreeAt)),
      submittedAt: new Date().toISOString(),
    };
    if (r.receipt) {
      row.receipt = r.receipt;
      row.receiptUrl = STATUS_URL;
    }
    saveClaim(row);
    out(publicOutcome(r, row.status));
  }
} catch (err) {
  // Never include err.message: execFileSync embeds the curl command line,
  // including Authorization: Bearer <receipt> and the signature body.
  const code = String(err?.code || "curl_error").replace(/[^A-Za-z0-9_]/g, "").slice(0, 32) || "curl_error";
  try {
    const claim = readClaim();
    if (mode === "status" && claim?.status === "queued" && validReceipt(claim.receipt)) {
      saveClaim({ ...claim, retryAfterSeconds: 30, nextAt: iso(Date.now() + 30000) });
    } else if (mode === "submit" && submittedNonce && submittedAddress) {
      // The pre-POST submitted_unknown row is already the safe state.
      if (!claim || String(claim.nonce || "") !== submittedNonce) {
        saveClaim({
          address: submittedAddress, nonce: submittedNonce,
          status: "submitted_unknown", reason: "transport_error_" + code,
          reasonCode: "transport_error", reusable: true,
          retryAfterSeconds: 30, nextAt: iso(Date.now() + 30000),
          submittedAt: new Date().toISOString(),
        });
      }
    }
  } catch {}
  out({
    ok: false, status: 0, reason: "transport_error_" + code,
    reasonCode: "transport_error", queue: "", action: "", amount_flop: "",
    retry_after_seconds: 30, claim_status: "unknown", reusable: true,
    next_eligible_at: "", next_free_at: "",
  });
  process.exitCode = 1;
} finally {
  releaseLock();
}
