#!/usr/bin/env node
import fs from "node:fs";
import { execFileSync } from "node:child_process";
const BASE = "/opt/flop-agent";
const modPath = `${BASE}/claim-deps/node_modules`;
const { Keyring } = await import(`${modPath}/@polkadot/keyring/index.js`);
const { cryptoWaitReady } = await import(`${modPath}/@polkadot/util-crypto/index.js`);
function getArg(flag, def = "") { const i = process.argv.indexOf(flag); return (i !== -1 && i + 1 < process.argv.length) ? process.argv[i + 1] : def; }
const keystorePath = getArg("--keystore", `${BASE}/keys/agent-01.json`);
const pwEnvName = getArg("--password-env", "FLOP_PW");
const nonce = getArg("--nonce", String(Date.now()));
let addr = getArg("--address", "");
const ks = JSON.parse(fs.readFileSync(keystorePath, "utf8"));
if (!addr) addr = ks.address || "";
if (!addr) { console.log(JSON.stringify({ ok: false, status: 0, reason: "missing_address", retry_after_seconds: 0 })); process.exit(1); }
let pw = process.env[pwEnvName] || "";
if (!pw && fs.existsSync(`${BASE}/keys/.password`)) pw = fs.readFileSync(`${BASE}/keys/.password`, "utf8").trim();
await cryptoWaitReady();
const keyring = new Keyring({ type: "sr25519", ss58Format: 42 });
const pair = keyring.addFromJson(ks);
pair.unlock(pw);
const msg = `flop-faucet-agent/v1|0x918abd58fb16306b30ef3886514cfaebffecb4de43e82b6f8ec4795c43cfd800|${addr}|${nonce}`;
const sig = "0x" + Buffer.from(pair.sign(msg)).toString("hex");
function curlJson(method, url, bodyObj = null) {
  const args = ["-sS", "-m", "30", "-D", "-", "-X", method, "-H", "Accept: application/json"];
  if (bodyObj !== null) args.push("-H", "Content-Type: application/json", "--data-binary", JSON.stringify(bodyObj));
  args.push(url);
  const raw = execFileSync("curl", args, { encoding: "utf8", env: process.env });
  const sep = raw.includes("\r\n\r\n") ? "\r\n\r\n" : "\n\n";
  const parts = raw.split(sep);
  let hdr = "", body = raw;
  for (let i = 0; i < parts.length - 1; i++) { if (parts[i].startsWith("HTTP/")) { hdr = parts[i]; body = parts.slice(i + 1).join(sep); } }
  const sm = hdr.match(/^HTTP\/\S+\s+(\d+)/m);
  const httpStatus = sm ? Number(sm[1]) : 0;
  const lm = hdr.match(/^location:\s*(.+)$/im);
  const location = lm ? lm[1].trim() : "";
  let data = {};
  try { data = JSON.parse(body.trim()); } catch { data = { raw: body.trim().slice(0, 500) }; }
  return { httpStatus, location, data };
}
const CLAIM_URL = "https://faucet.flop.network/v1/testnet/agent-claims";
try {
  let res = curlJson("POST", CLAIM_URL, { address: addr, nonce, signature: sig, async: true });
  if (res.httpStatus === 202) {
    const d = res.data || {};
    let pollUrl = d.receiptUrl || d.receipt_url || d.statusUrl || d.status_url || d.pollUrl || d.poll_url || res.location || "";
    const rid = d.receiptId || d.receipt_id || d.id || d.claimId || d.claim_id || "";
    if (!pollUrl && rid) pollUrl = `${CLAIM_URL}/${rid}`;
    else if (pollUrl && pollUrl.startsWith("/")) pollUrl = `https://faucet.flop.network${pollUrl}`;
    if (pollUrl) {
      for (let i = 0; i < 45; i++) {
        await new Promise((r) => setTimeout(r, 3000));
        res = curlJson("GET", pollUrl, null);
        const st = String(res.data?.status || "").toLowerCase();
        if (res.httpStatus !== 202 && !["pending", "queued", "processing", "in_progress"].includes(st)) break;
      }
    }
  }
  const d = res.data || {};
  const out = { ...d, ok: Boolean(d.ok ?? (res.httpStatus === 200 && !d.error && !d.reason)), status: res.httpStatus, reason: d.reason || d.error || d.message || "", retry_after_seconds: Number(d.retry_after_seconds ?? d.retryAfterSeconds ?? 0) || 0 };
  console.log(JSON.stringify(out));
} catch (err) {
  console.log(JSON.stringify({ ok: false, status: 0, reason: String(err?.message || err), retry_after_seconds: 0 }));
  process.exit(1);
}
