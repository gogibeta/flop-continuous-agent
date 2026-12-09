#!/usr/bin/env node
// FLOP Testnet Async Faucet Claimer (Dec 9 2026 queue lane: async: true)
// Spec: https://flop.network/llms.txt ("Get Testnet FLOP")
//
// Signs `flop-faucet-agent/v1|<genesis>|<address>|<nonce>` locally with the
// keystore in /opt/flop-agent/keys/agent-01.json (password from FLOP_PW or
// /opt/flop-agent/keys/.password), submits POST /v1/testnet/agent-claims with
// `"async": true`, and on HTTP 202 polls GET /v1/testnet/agent-claims/status
// with `Authorization: Bearer <receipt>` (never printing or logging the receipt
// or password). Supports optional HTTPS_PROXY via curl for clean proxy tunnels.
//
// Usage: node claim-async-faucet.mjs [--nonce <ms>]
// Outputs a single sanitized JSON object to stdout.
import fs from 'node:fs';
import { execFileSync } from 'node:child_process';

const BASE = process.env.FLOP_DIR || '/opt/flop-agent';
const KEYSTORE = process.env.KEYSTORE || `${BASE}/keys/agent-01.json`;
const PASSWORD_FILE = process.env.PASSWORD_FILE || `${BASE}/keys/.password`;
const ADDR = process.env.FLOP_ADDR || '5GFHARePp7CYxK4yiC8b4nK5U56TekeCBBZJV88gUAPXD3PJ';
const GENESIS = '0x918abd58fb16306b30ef3886514cfaebffecb4de43e82b6f8ec4795c43cfd800';
const FAUCET = 'https://faucet.flop.network';
const PROXY = process.env.HTTPS_PROXY || process.env.HTTP_PROXY || '';

let nonce = String(Date.now());
const nIdx = process.argv.indexOf('--nonce');
if (nIdx !== -1 && process.argv[nIdx + 1]) nonce = String(process.argv[nIdx + 1]);

function curlJson(method, url, { body = null, bearer = null, timeout = 25 } = {}) {
  const args = [
    '-sS',
    '--max-time', String(timeout),
    '-X', method,
    '-H', 'Accept: application/json',
    '-H', 'User-Agent: flop-continuous-agent/2.0',
    '-w', '\n%{http_code}',
  ];
  if (PROXY) args.push('--proxy', PROXY);
  if (bearer) args.push('-H', `Authorization: Bearer ${bearer}`);
  if (body !== null) {
    args.push('-H', 'Content-Type: application/json', '--data-binary', JSON.stringify(body));
  }
  args.push(url);
  try {
    const raw = execFileSync('curl', args, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] });
    const cut = raw.lastIndexOf('\n');
    const text = cut >= 0 ? raw.slice(0, cut) : '';
    const http = parseInt(cut >= 0 ? raw.slice(cut + 1).trim() : '0', 10) || 0;
    let data = null;
    try { data = JSON.parse(text); } catch {}
    return { http, data, text: text.slice(0, 300) };
  } catch (e) {
    return { http: 0, data: null, text: String(e.stderr || e.message || 'curl_error').slice(0, 200) };
  }
}

const modPath = `${BASE}/claim-deps/node_modules`;
const { Keyring } = await import(`${modPath}/@polkadot/keyring/index.js`);
const { cryptoWaitReady } = await import(`${modPath}/@polkadot/util-crypto/index.js`);
await cryptoWaitReady();

const password = (process.env.FLOP_PW || fs.readFileSync(PASSWORD_FILE, 'utf8')).trim();
const ksJson = JSON.parse(fs.readFileSync(KEYSTORE, 'utf8'));
const pair = new Keyring({ type: 'ed25519', ss58Format: 42 }).addFromJson(ksJson);
pair.decodePkcs8(password);
if (pair.address !== ADDR) {
  console.log(JSON.stringify({ ok: false, status: null, reason: 'keystore_mismatch', message: 'Keystore address mismatch' }));
  process.exit(2);
}

const msg = `flop-faucet-agent/v1|${GENESIS}|${ADDR}|${nonce}`;
const signature = '0x' + Buffer.from(pair.sign(new TextEncoder().encode(msg))).toString('hex');

const res = curlJson('POST', `${FAUCET}/v1/testnet/agent-claims`, {
  body: { address: ADDR, nonce, signature, async: true },
  timeout: 25,
});

if (res.http === 0) {
  console.log(JSON.stringify({ ok: false, status: null, nonce, reason: 'network_or_proxy_error', message: res.text }));
  process.exit(1);
}

const d = res.data || {};

// Immediate 200 success
if (res.http === 200 && (d.success || d.ok || d.txHash)) {
  console.log(JSON.stringify({
    ok: true, status: 200, nonce, async: true,
    amount: d.amount ?? null, tier: d.tier ?? null,
    txHash: d.txHash ?? null, txStatus: d.status ?? 'included',
  }));
  process.exit(0);
}

// Async queue reservation (HTTP 202) -> poll /v1/testnet/agent-claims/status with Bearer receipt
if (res.http === 202 && d.receipt) {
  const receipt = String(d.receipt); // NEVER print or log receipt
  let waitSec = Number(d.retryAfterSeconds ?? d.retry_after_seconds ?? 5) || 5;
  waitSec = Math.max(2, Math.min(30, waitSec));
  for (let poll = 1; poll <= 24; poll++) {
    await new Promise((r) => setTimeout(r, waitSec * 1000));
    const st = curlJson('GET', `${FAUCET}/v1/testnet/agent-claims/status`, { bearer: receipt, timeout: 20 });
    const sd = st.data || {};
    if (st.http === 200 && (sd.success || sd.txHash || sd.status === 'included' || sd.status === 'finalized')) {
      console.log(JSON.stringify({
        ok: true, status: 200, nonce, async: true, polls: poll,
        amount: sd.amount ?? null, tier: sd.tier ?? null,
        txHash: sd.txHash ?? null, txStatus: sd.status ?? 'included',
      }));
      process.exit(0);
    }
    if (st.http === 202 || sd.status === 'pending' || sd.status === 'queued') {
      const nextWait = Number(sd.retryAfterSeconds ?? sd.retry_after_seconds ?? 5) || 5;
      waitSec = Math.max(2, Math.min(30, nextWait));
      continue;
    }
    if (st.http === 502 || sd.reason === 'transfer_failed') {
      console.log(JSON.stringify({
        ok: false, status: st.http || 502, nonce, async: true,
        reason: sd.reason || 'transfer_failed',
        retry_after_seconds: sd.retryAfterSeconds ?? sd.retry_after_seconds ?? 30,
        message: String(sd.error || sd.message || 'Async transfer failed').slice(0, 180),
      }));
      process.exit(1);
    }
  }
  console.log(JSON.stringify({
    ok: false, status: 202, nonce, async: true,
    reason: 'async_still_pending', retry_after_seconds: 30,
    message: 'Queued in async lane (202); still pending after polling window',
  }));
  process.exit(0);
}

// Refusal / busy / 429 / 403 / other
console.log(JSON.stringify({
  ok: false,
  status: res.http,
  nonce,
  async: true,
  reason: d.reason ?? null,
  action: d.action ?? null,
  retry_after_seconds: d.retryAfterSeconds ?? d.retry_after_seconds ?? null,
  message: String(d.error || d.message || res.text || '').slice(0, 200),
}));
process.exit(1);
