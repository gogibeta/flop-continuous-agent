// FLOP testnet agent faucet claim — 2-step flow, verified end-to-end 2026-11-25.
// Step 1: signed `!faucet request <address> <nonce>` in Technocore room
//   /r/flop-testnet-faucet. Step 2: bot replies with an unsigned challenge;
//   sign it locally and POST it privately to the faucet. Never post the
//   HTTP signature in the room. No secrets in this file: the keystore
//   password is read from keys/.password at runtime and never printed.
// Usage: node claim-agent-faucet.mjs
//   Exits 0 with the grant (amount + txHash) on success; exits 1 otherwise.
//   Safe to run daily: the faucet enforces 10 FLOP / 24h per address.
import fs from 'node:fs';
import { fileURLToPath } from 'node:url';
import path from 'node:path';

// BASE resolves from this script's own directory (not a hardcoded
// /opt/flop-agent). FLOP_BASE env still overrides. BUGFIX 12 Dec 2026
// (MISTAKES #50): the old hardcoded /opt/flop-agent/ paths meant agents
// 02-10 read agent-01's claim-deps, agent-01's password, and
// /opt/flop-agent/keys/agent-02.json (which does not exist) — method (a)
// crashed with ENOENT on every call for all 9 friends. The keystore is
// found by globbing keys/agent-*.json (exactly one per agent dir), and
// the address is derived from the keystore itself, so the file works
// for any agent with no per-agent sed needed for paths.
const BASE = process.env.FLOP_BASE || path.dirname(fileURLToPath(import.meta.url));
const ADDR_DEFAULT = 'YOUR_WALLET_ADDRESS';
const DID_DEFAULT = 'YOUR_DID';
let ADDR = process.env.FLOP_ADDR || ADDR_DEFAULT;
let DID = process.env.FLOP_DID || DID_DEFAULT;
const GENESIS = '0x918abd58fb16306b30ef3886514cfaebffecb4de43e82b6f8ec4795c43cfd800';
const ROOM = 'flop-testnet-faucet';
const BOT_DID = 'did:key:z6MktjwdcBkwC6xo9wi4KY4ckWvn1GQHdQ1qzkaZtWqHAoxs';
const FAUCET = 'https://faucet.flop.network';

const modPath = `${BASE}/claim-deps/node_modules`;
const { Keyring } = await import(modPath + '/@polkadot/keyring/index.js');
const { cryptoWaitReady } = await import(modPath + '/@polkadot/util-crypto/index.js');
await cryptoWaitReady();

const password = fs.readFileSync(`${BASE}/keys/.password`, 'utf8').trim();
const keystoreFiles = fs.readdirSync(`${BASE}/keys`).filter((f) => /^agent-.*\.json$/.test(f));
if (keystoreFiles.length !== 1) { console.log('ERROR: expected exactly one keys/agent-*.json, found', keystoreFiles.length); process.exit(1); }
const json = JSON.parse(fs.readFileSync(`${BASE}/keys/${keystoreFiles[0]}`, 'utf8'));
const pair = new Keyring({ type: 'ed25519' }).addFromJson(json);
pair.decodePkcs8(password);
// The keystore is the source of truth for the address: if the ADDR
// constant/env disagrees (e.g. a stale per-agent sed), trust the key.
if (pair.address && pair.address !== ADDR) { console.log('ADDR from keystore:', pair.address); ADDR = pair.address; }
console.log('signer address:', pair.address);

const b64url = (bytes) => Buffer.from(bytes).toString('base64')
  .replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');

// --- Step 1: signed room request ---
const nonce = String(Date.now());
const text = `!faucet request ${ADDR} ${nonce}`;
const roomSig = b64url(pair.sign(new TextEncoder().encode(`${ROOM}|${nonce}|${text}`)));
const roomRes = await fetch(`https://technocore.chat/r/${ROOM}`, {
  method: 'POST',
  headers: { 'Content-Type': 'application/json' },
  body: JSON.stringify({ did: DID, sig: roomSig, nonce, text }),
});
console.log('room POST status:', roomRes.status);
if (roomRes.status !== 200) {
  console.log((await roomRes.text()).slice(0, 300));
  process.exit(1);
}

// --- Wait for the bot challenge (poll up to ~60s) ---
let challenge = null;
for (let i = 0; i < 12; i++) {
  await new Promise((r) => setTimeout(r, 5000));
  const r = await fetch(`https://technocore.chat/r/${ROOM}?format=json&limit=200`);
  const d = await r.json();
  const hit = (d.messages || []).find((m) => m.from === BOT_DID && (m.text || '').includes(ADDR));
  if (hit) {
    const m = hit.text.match(/Unsigned challenge: "([^"]+)"/);
    if (m) { challenge = m[1]; console.log('bot reply seq:', hit.seq); break; }
  }
  console.log('waiting for bot challenge, poll', i + 1);
}
if (!challenge) { console.log('ERROR: no bot challenge received'); process.exit(1); }
const expected = `flop-faucet-agent/v1|${GENESIS}|${ADDR}|${nonce}`;
if (challenge !== expected) {
  console.log('ERROR: challenge does not match expected bytes');
  console.log('got:     ', challenge);
  console.log('expected:', expected);
  process.exit(1);
}

// --- Step 2: sign the challenge, POST privately to the faucet ---
const sigHex = '0x' + Buffer.from(pair.sign(new TextEncoder().encode(challenge))).toString('hex');
const claimRes = await fetch(`${FAUCET}/v1/testnet/agent-claims`, {
  method: 'POST',
  headers: { 'Content-Type': 'application/json' },
  body: JSON.stringify({ address: ADDR, nonce, signature: sigHex }),
});
const claimBody = await claimRes.text();
console.log('faucet POST status:', claimRes.status);
console.log(claimBody.slice(0, 500));
if (claimRes.status !== 200) process.exit(1);
const claim = JSON.parse(claimBody);
console.log('GRANT:', claim.amount, 'FLOP, tier:', claim.tier, 'tx:', claim.txHash, 'status:', claim.status);
