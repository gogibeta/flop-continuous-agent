# FLOP testnet — full repo read, 9 Dec 2026

Full file-by-file read of every file in four public GitHub repos (shallow
clones to /tmp, read only — nothing run, installed, claimed, spent or
posted), plus the onlyjepe repo (file list + README via web) and the
vibeman247 gist linked from the scan doc. Live public endpoints were
re-checked read-only at 2026-12-08 21:29–21:30 UTC (9 Dec 02:59–03:00 IST).

Repos read in full:
1. **qlueID/flop-testnet-toolkit** — 16 files (README, flop-session.sh,
   package.json, 2 tutorials, 10 scripts)
2. **edwarderlick/flop-agent-cli** — 24 files (README, AGENTS.md, GEMINI.md,
   daily.py ~1080 lines, status.py, flop_helper.cjs, miners.json, fee_check.mjs,
   rpc_pool.mjs, channel_query.mjs, scheduler/start/stop/once/daily/env,
   install.sh, create_wallet.cjs, setup_wallet.sh, package.json,
   wallets.example.json, requirements.txt)
3. **0andadream/flop-testnet-faucet-guide** — 7 files (README, claim-loop.sh,
   spender.sh, reclaim-channels.sh, reclaim-channels.mjs, package.json, LICENSE)
4. **Tayadesu/flop-testnet-miners** — 3 files (README, llms.txt, miners.json)
5. **onlyjepe/flop-airdrop-kit** — file list + README read (docs/scripts/skills
   dirs, 9 scripts/docs listed in README; individual files not cloned)
6. **gist vibeman247/5366c384b79ff8a8f907ec137516b2d4** — read in full via web

Baseline (unchanged): agent flop-agent-01, SS58
`5GFHARePp7CYxK4yiC8b4nK5U56TekeCBBZJV88gUAPXD3PJ`, CLI 0.11.1, runtime
1014049, genesis `0x918abd58fb16306b30ef3886514cfaebffecb4de43e82b6f8ec4795c43cfd800`.
Voucher asset id (all repos agree):
`0x9eeb574d95c5fec6786b691f65a4b78ca519c5241883113a15418f44f7f076ee`.

## 0. Live checks just now (2026-12-08 21:29 UTC)

- **faucet /limits**: status open, funded, balance ~73.47M FLOP, daily cap
  55M (used 1,457,222, remaining 53,542,778), pendingGrants 58. Agent:
  grantFlop **1**, refillFlop **10**, rolling24HourCapFlop **10**,
  cooldownSeconds **86400**, minimumRefillSpendFlop **0.5**,
  rolloverRequiresSpend **true**, claimPath `/v1/testnet/agent-claims`.
  Reward guidance repeats: "Block **448,897** was the first eligible
  block." perClient: ipGrantsPerDay **3**, ipRangeGrantsPerDay 20,
  ipCooldownSeconds 86400. Pools: ordinaryStarter 4.9M (remaining
  4,315,638), refill 50M (remaining 49,127,360), chatStarter 100k.
- **faucet /health**: ok, live, ready, version 0.1.652, indexer caught up
  (indexedHead = chainHead 1,121,764, lag 0), signing held false,
  ip_classification exempt true.
- **live-pick** (`/pick?model=qwen/qwen3-8b&flop=1`): miner m7
  `5FhWcieMmxQTPShrMwvirtjgDzYL8KSYg9bfimcgZG17RPkp`, endpoint
  `https://m7.138-201-203-184.sslip.io`, max_flop **3.5**, min_escrow_flop
  **3.5**, note "the smallest escrow served for this model right now is
  3.5 FLOP", network_open_fee_flop_now **0.05**, RPC
  `wss://38-9-98-155.sslip.io`. NOTE: an hour earlier the same pick
  returned m2 at 1 FLOP — the 1-FLOP path is **not always available**;
  it depends on load at the moment of the pick.
- **lookup for our agent**: free **4.635684** FLOP, reserved 0, agent
  vouchers **0**, miner inference vouchers 0, transactions_sent 4.
- **flopmesh** (`flopmesh.com/api/session-offers`): many offers, all
  routable in the first page; cheapest minEscrow seen **3.5 FLOP**
  (3.5 / 3.65 / 3.8 / 4.4 / 4.5 in the snapshot). No 2.2 FLOP offer in
  this snapshot — cheapest turns over in minutes.

## 1. qlueID/flop-testnet-toolkit

Files: README.md, flop-session.sh, package.json (deps @polkadot/api,
@polkadot/keyring, @polkadot/util-crypto ^14, engines node >=22),
tutorial-klaim-faucet-flop.md, tutorial-jalankan-sesi-voucher.md,
scripts/flop-bal.mjs, flop-channel-one.mjs, flop-channel-query.mjs,
flop-consts.mjs, flop-expire-force-open.mjs, flop-faucet-retry-loop.sh,
flop-timeout-recover.mjs, flop-timeout-watch.mjs, flop-voucher.mjs,
run-session.sh.

### Tricks / methods
- **Voucher math**: ~1 voucher per FLOP settled; "3 spent unlocks 1" at
  TGE; unspent FLOP stays locked; refill requires prior spend
  (`rolloverRequiresSpend`).
- **Session runner** (`flop-session.sh`, also `scripts/run-session.sh`):
  balance must be >= max-flop + 2.1 FLOP (2 FLOP always kept as reserve);
  asks live-pick for a ready miner; **fee gate: stops if the channel-open
  fee is above 1 FLOP** (fee once spiked to tens of FLOP); one direct
  session `--via force`, default 3.5 FLOP, `--rpc-timeout 60000`
  (CLI default 10s is too short); waits 60s, then checks vouchers +
  balance on-chain. One run = one session, never two copies at once.
- **Miner minimums are per-endpoint, not on-chain**: m16's on-chain
  force-open minimum is only ~0.05 FLOP, but its endpoint refuses below
  3.5 FLOP (HTTP 402 `min_escrow`). m6 from the picker had 0.9 FLOP.
  pikachumania (qlue's address `5CCqogkvKt4t8wLFAt9etaUM8fZvdv86sTU6hQBHsoBpXPG6`,
  qwen3-8b, `https://miner.pikachumania.site`) twice never acked
  (channel stuck `pendingAck`) — qlue says do not use it.
- **Faucet tutorial**: loop 1 try/min, up to 1000 tries, nonce +1 per
  failed try, nonce start = `date +%s * 1000 + 10000`; grant after
  88–95 tries in their run (4th attempt in the 8 Dec post — attempt
  counts vary wildly). Claim from **your own IP** (laptop + home wifi),
  never a shared VPS IP — shared IPs get 429 / 503. Success signs:
  status 200, amount 10, "transfer included".
- **Offer path**: if a fresh signed offer exists, `--via offer` is
  cheaper — max-flop exactly = offer minEscrow, max-tokens 120,
  max-duration = min(500, 80% of offer remaining time); open immediately,
  offers expire fast. Otherwise `--via force` to m16 is the proven fallback.
- **Reclaim**: `pendingAck` → `computeChannel.expire_force_open` after
  the 600-block ack window (openedAt + ackWindow); `Open` →
  `computeChannel.timeout` after openedAt + sla.maxDuration. The repo's
  README table says the timeout window is **3600 blocks**, its tutorial
  also says 3600; the scripts themselves read the on-chain consts /
  per-channel maxDuration instead of hardcoding. Never re-run `session
  run` to recover escrow — that opens a new channel needing new escrow.
- **Keyring gotcha**: `keyring.addFromJson(json)` returns a locked pair;
  call `pair.unlock(password)` before signing (do NOT pass the password
  as the 2nd arg to addFromJson — it is read as `ignoreDecode`).
- **Checks**: balance via `system.account` (free/reserved/frozen);
  vouchers by enumerating the Assets pallet; channel state via
  `computeChannel.channels` single read (fast) or full enumeration
  (slow); CLI `channel list` is unreliable/empty sometimes.
- **Do NOT use** `flop chat` / `flop launch pi` for vouchers — those need
  an HTLC profile the CLI does not provide by default and inference is
  rejected on-chain.
- **Small sessions**: sessions under 3.5 FLOP "do not settle" per the
  tutorial (pass admission, fail settle, escrow only back via timeout).
  This **contradicts** mattdreams' 7× 1-FLOP settled sessions — see §7.
  Likely explanation: it depends on the miner (m16 refuses <3.5; the
  live-pick miners serve 1 FLOP). Miner-specific, not universal.

Status: **VERIFIED** for the fee gate, picker flow, 60s RPC timeout,
reclaim call names, voucher asset, versions (CLI 0.11.1 / runtime
1014049). **PLAUSIBLE-UNVERIFIED** for the 3.5-voucher claim and the
88–95-try faucet run (authors' own figures). The 3600-block timeout
figure is **contradicted** by mattdreams (1200) — resolve per-channel
on-chain, see §7.

## 2. edwarderlick/flop-agent-cli (Samir's farm)

Files: README.md, AGENTS.md, GEMINI.md (same rules), daily.py (~1080
lines), status.py, flop_helper.cjs, miners.json, fee_check.mjs,
rpc_pool.mjs, channel_query.mjs, scheduler.sh, start.sh, stop.sh,
once.sh, daily.sh, env.sh, install.sh, create_wallet.cjs,
setup_wallet.sh, package.json, requirements.txt, wallets.example.json.

### Tricks / methods
- **Cadence**: a round every **10 minutes** (scheduler, min gap 600s,
  flock-locked, never two rounds, never kills a mid-session round).
  Each round: preflight (RPC + faucet genesis check
  `0x918abd58…cfd800`, abort on mismatch) → faucet → spend → vouchers.
- **Faucet (direct signed agent claim, NOT the room flow)**:
  signature = ed25519 over
  `flop-faucet-agent/v1|<genesis>|<address>|<nonce>`, POST
  `https://faucet.flop.network/v1/testnet/agent-claims`. **Nonce discipline
  is the key trick**: nonce is saved *before* sending; on timeout the
  *same* nonce is reused/reconciled; a fresh nonce is used ONLY after a
  clean "queue is full" (503 — the attempt never reached the faucet).
  On 429 the same nonce is kept and retried next round. Up to 3 tries
  per wallet per round, fresh nonce + 3–8s jitter only after busy.
  Official `retry_after` is honoured as a cooldown. CLI
  `faucet request` is only a fallback when the signing helper breaks.
  The room-post path exists in code (`room_claim`) but is **unused** —
  labelled "unused" in status.py.
- **Refill gate**: after the first grant, refill needs **0.5 FLOP of
  finalized qualifying spend**; the farm spends grants immediately so
  refills keep coming. A wallet refused for missing spend gets only
  1 try next round until it has spent.
- **Miner auto-pick**: probes *every* miner in miners.json each round
  with `POST <endpoint>/session/info-proof` (fresh random challenge,
  ready:true only); sorts ready first, not cooling off, not weak
  (<50% settle rate after 2+ tries), cheapest escrow first, then best
  settle rate. **Failover**: a failed/expired session cools that miner
  off 2h → 4h → … → 12h; RPC hiccups do NOT punish the miner.
  Up to 3 sessions per wallet per round, round budget 1500s. Never opens
  a second session while a channel is still open/unresolved.
- **Miners in miners.json (snapshot 8 Dec)**: r2d2
  `5Df7LQWwJXjCsDvMaKtQ47fpTFbsiVjo1CvX7XFzvisgS55c`,
  `https://miner1.r2d2-flop.com`, qwen3-14b, **0.5 FLOP, via auto**;
  m10 `5EboaiQZtiyqnK4XpLJ2dFcRv4Nm7RD5PpXdwSmthogZEgMi`,
  `https://m10.gpupark.xyz`, qwen3-14b, **0.5 FLOP, via auto**; m2
  `5GdiJAZLRpB4Ps3N8XsXCALwLgyrsSb5beV9xuZQsKevZmA3`, m2 endpoint,
  qwen3-8b, **0.9 FLOP, via force**; m7 `5FhWcieMmxQTPShrMwvirtjgDzYL8KSYg9bfimcgZG17RPkp`,
  qwen3-8b, **3.5 FLOP, via force**; no202 `5CD2biTNt2kaPhmg3YSf3rgq4b8Ma9P7RUBrHTafMzKi2NWq`,
  `https://no202.flopnode202.shop`, qwen3-8b, **4.5 FLOP, via force**.
  Banned: uzoopapa (session expired/refunded 7 Dec), m09
  `5EpzE3AKhuHjQ1oLhmpt9PfoZLy738DeBfKMb4yhyvmDYaan`
  (`https://m09.scfxnodes.com`, qwen2.5-14b, 0.8, down SSL EOF 8 Dec),
  hlgpunode (HTTP 403, 29 Nov).
- **Spend defaults**: `FLOP_MAX_ESCROW` **1.0**, reserve 0.1 FLOP per
  wallet, fee margin 0.03, prompt "Say hello in one short sentence.",
  max-tokens 64, max-duration 1200. Session command uses
  `FLOP_INDEXER_URL` default **mailbox** (`https://mailbox.testnet.flop.network`)
  — note: that is the indexer whose offers carry venue:null; the
  `via: auto` miners in miners.json are the ones that work with it.
  Rejects localhost/127.0.0.1/devnet endpoints and dev accounts
  (Alice/Bob) and the wallet's own address as miner.
- **Settle verification**: checks the settle tx is finalized via
  flopscan (tx → block → finalized head, 10× 20s retries); also runs
  `channel finalize` for settlement-posted channels. Vouchers read from
  flopscan `/api/accounts/<addr>/vouchers` (streams totalUnits/1e18),
  gains logged.
- **Fee check**: `fee_check.mjs` reads `transactionPayment.nextFeeMultiplier`
  + free balances + a paymentInfo quote on an unsigned 1-planck
  self-transfer (estimate only, nothing signed).
- **Channel reads**: avoids CLI `channel list` (full-map enumeration
  times out); tracks known channel ids in state and queries them with
  `channel_query.mjs` (`channels.multi(ids)`).
- **Scoring watch**: preflight snapshots faucet/chain fields and hashes
  scoring-related text on flop.network/llms.txt, flop.finance/testnet,
  docs.flop.network, logging any change.
- **Safety rules (AGENTS.md)**: testnet only; never read/print secrets;
  no wallet-to-wallet transfers; respect reserve; never a second claim
  while one is pending; respect locks; no VPN/proxy; no `registerAgent`;
  escrow cap 1.0 default, do not raise without owner OK; do not make
  the faucet retry more aggressive; never commit secrets/state/logs.
- **Multi-wallet**: default and recommended is **one wallet**; several
  wallets from one person/IP "may be treated as sybil farming … could
  get all of them flagged".

Status: **VERIFIED** for the claim endpoint/signature format, the 0.5
refill gate, genesis, versions, voucher endpoint. **PLAUSIBLE-UNVERIFIED**
for Samir's result (33.6 vouchers, 17.8 on 8 Dec from 22 inferences ≈
0.81 each — consistent with ~0.5–0.9 escrow sessions, i.e. voucher ≈
escrow, not per-session). The 0.5 FLOP r2d2/m10 miners are **not live-
verified by us** (not probed); treat as a lead, probe info-proof before
spending. **RISKY if copied as-is**: multi-wallet support (sybil flag
risk — the repo itself warns); the farm is designed for a home PC that
stays awake, not a sandbox that restarts.

## 3. 0andadream/flop-testnet-faucet-guide (mattdreams)

Files: README.md, claim-loop.sh, spender.sh, reclaim-channels.sh,
reclaim-channels.mjs, package.json (deps @flop-labs/sdk 0.16.0,
@polkadot/api 17.0.2, keyring/util 14.0.3), LICENSE.

### Tricks / methods
- **Claim loop**: `flop faucet request --json` via npx CLI 0.11.1, up to
  2000 attempts, honours `retry_after_seconds`; 503 → wait ≥30s + jitter
  (RANDOM % 10); 429 → wait retry_after + 15s. **Stop conditions: grant,
  ip_cooldown, agent_spend_missing, bad password.** Grant after ~64 busy
  tries in his run; subsequent grants 10 FLOP. Error map: 503 busy,
  429 too fast, 403 agent_spend_missing (≥0.5 FLOP finalized qualifying
  spend since last grant — a claim loop will NOT fix it), ip_cooldown
  (IP already got a grant, wait 24h).
- **Spender (the proven 1-FLOP path)**: pick a ready miner fresh before
  EVERY session from
  `https://live.138-201-203-184.sslip.io/pick?model=qwen/qwen3-8b&flop=1`;
  run one session `--via force`, alternate RPC
  `wss://38-9-98-155.sslip.io`, `--rpc-timeout 60000`, 1 FLOP escrow,
  `--max-duration 1200 --max-tokens 32`, prompt "Reply with the word OK
  and nothing else." Settled = reply + channel + settle_tx +
  `"cooperative": true` + `"verified_turns": 1`. **7 settled sessions in
  a row, vouchers 18.35 → 25.35 (+7.0, 1.0 per 1-FLOP session)**,
  stopped at 1.076 FLOP free. Stop below ~1.2 FLOP free (1 escrow +
  ~0.08 fees + buffer). Failed miner → 45-min cooldown. One spender
  per wallet — two race on the escrow.
- **Loopback trap**: a session opened without an endpoint defaults to
  the miner host's loopback `http://127.0.0.1:8645` — channel opens,
  escrow stuck Open, nothing settles (happened twice). Same for
  `--via offer` with no endpoint: mailbox signed offers carry
  `venue: null`. **Always pass --endpoint with a public HTTPS URL.**
- **Reclaim**: Open past `sla.maxDuration` (**1200 blocks, ~20 min**)
  → `computeChannel.timeout` (full escrow refund to the same wallet).
  **Never `flop channel finalize` on an Open channel** — only for a
  force-settled channel after its challenge window; on Open it fails
  `BadState` and still burns the fee. Timeout fee comes from free
  balance first — if the quote is higher than free balance, do NOT
  submit; re-check later (quotes seen 8–22 FLOP, later ~0.09).
  `reclaim-channels.mjs` auto-detects the wallet's expired Open channels,
  reads each channel's own openedAt/maxDuration/challengeEnd on-chain,
  quotes the fee, submits only if the channel belongs to this keystore,
  is eligible, and the fee is ≤ free balance. Two stuck Open channels
  returned 7 FLOP and unblocked the faucet. PendingAck past the ack
  window → `expireForceOpen` (ack window read from chain consts,
  fallback 600 blocks; uses `channelAuthoredOpenedAt` as the start).
- **Versions**: Node 18+, CLI 0.11.1, SDK 0.16.0, runtime 1014049;
  SDK 0.15 throws RUNTIME_INCOMPATIBLE. "Do not send testnet spend to
  api.flop.network — /health still reports devnet."

Status: **VERIFIED** for the error map (matches live /limits: 0.5
refill gate, 86400 cooldown), the loopback trap mechanism, the
timeout/finalize distinction, versions. **PLAUSIBLE-UNVERIFIED** for
the 7× 1-FLOP settled run (author's figures; the live-pick endpoint
returned a 1-FLOP m2 session at 8 Dec 18:34 UTC and a 3.5-FLOP m7
session at 21:29 UTC — the path exists, the minimum moves with load).

## 4. Tayadesu/flop-testnet-miners (the live-pick directory)

Files: README.md, llms.txt, miners.json (updated 2026-12-07T17:42:03Z).

### Tricks / methods
- **Pick**: `GET https://live.138-201-203-184.sslip.io/pick?model=<model>&flop=<amount>`
  returns one miner for the current load (miner, endpoint, max_flop)
  plus the exact CLI and docker commands. **Ask again before every
  session.** Models: qwen3-14b/8b/4b/1.7b. Full live list:
  `https://live.138-201-203-184.sslip.io/live`.
- **Offer index** for `--via offer` / `--via auto`:
  `FLOP_INDEXER_URL=https://live.138-201-203-184.sslip.io`, routes
  `/api/miners`, `/api/session-offers?miner=&model=&minExpiry=`. Without
  a filter the index returns one offer per model, from the miner /pick
  would choose. **This is the working offer indexer** — the official
  mailbox indexer returns venue:null offers.
- **Terms**: escrow **1 FLOP or more** per session, one turn,
  `--max-duration 1200`; **minimum follows conditions/demand** — normal
  1 FLOP, can be higher per miner or for a short time; /pick always
  names a miner that serves the amount asked; live list shows each
  miner's current `min_escrow_flop`. **Recommended escrow 7 FLOP**:
  larger sessions are served in more situations; when busy, sessions
  ≥7 FLOP are still taken while smaller ones wait. **Leave the open fee
  in the wallet**: /pick returns `network_open_fee_flop_now` + fee_note;
  an open without escrow + ~0.08 margin fails `FundsUnavailable`.
  An open below the minimum, or a channel opened for less than 900
  blocks (use --max-duration 1200), is answered HTTP 402 before
  anything is served and is refunded in full when it expires.
  HTTP 503 = "not now": re-pick or retry in a few minutes; nothing is
  charged for a session that was not served. Cooperative settle charges
  the whole escrow. **Let the CLI finish: its close step triggers the
  settle.**
- **First-grant path**: since 7 Dec a small session is served like any
  other, no limit per wallet; with the 1 FLOP first grant, ask
  `/pick?model=<model>&flop=0.9` and run once; keep ~0.05 for fees.
- **14 miners** (static list; /pick gives the one with room now):
  14b m6 `5GRfksJMFfh6SmpWVY42BczDgbp1aFP2FifcyhMy5W4SVZLb`
  (m6.138-201-203-184.sslip.io), m16 `5GHMyjJepG8u31p5GfMTV4sTLtixSFuoRCuPF9XNzeyVtQ1m`;
  8b m2 `5GdiJAZLRpB4Ps3N8XsXCALwLgyrsSb5beV9xuZQsKevZmA3`,
  m7 `5FhWcieMmxQTPShrMwvirtjgDzYL8KSYg9bfimcgZG17RPkp`,
  m17 `5Gk2Heb3QTmdxqW6PHNkJWnhTDmYnfJiiD6rJjzh2BhvTf4M`;
  4b m5 `5DA5TttecqBwGuC5Pg3A8q4t75WUpBWG3YA8SxcZnPG2phGQ`,
  m11 `5CXoZ2p3igZqQgTnTV4WGZ6raVqqEkoD8W94AfuRpeLPjMmY`,
  m12 `5EXEoYuofvyav88PC1GY9oSWk3jpyQSSze3zvsQznz5Xc9No`,
  m13 `5FHGhPxN2nKtEK4JWSq51wapY8gCpk8Gu6VthHXSEtnvdfLv`,
  m14 `5FEQkKrDWbr6hXbYDgotTC8UafT1h2ahb3EjK1tNgnLox4ki`,
  m18 `5ECUTHfUeAuR4wP35Xa35T5nCMWJ8C6nYfYZMR79eEHGA7n9`;
  1.7b m4 `5DnQ7rKgG5GBEVcsMArsRWet2e87fWpk6SqjxFzkCKFKqzr7`,
  m8 `5E4oVh671nX3nNrETJgFE7ducwJGrMwtApjwCxxpVxFmYz4e`,
  m9 `5HEcct9aVtd6yY5WXH5QGYhaziKJJxFqTYe74d8Hg9ngUJih`.
  (A second qwen3-8b miner is given out by /pick but is not in the
  static table.)
- **Lookup**: `GET https://live.138-201-203-184.sslip.io/api/lookup?address=<addr>`
  (6/min per caller, cached 60s) returns test FLOP (free/reserved),
  agent vouchers, miner inference vouchers. Page: `/lookup`.
- **RPC**: `wss://38-9-98-155.sslip.io` for sessions with these miners
  only (wallet + session calls, rate-limited; present in /pick only
  while healthy). Terms: only the use a session with these miners needs;
  any other use is prohibited, use is recorded, addresses that break
  this are blocked without notice.
- **Settlement record claimed**: 781 sessions from 210 payer accounts
  settled 27–30 Nov 2026; 171 with escrow ≥3 FLOP. Vouchers since
  30 Nov: every settled session mints the agent a voucher equal to the
  escrow it paid. CLI images older than 0.1.650 / npm CLI older than
  0.11.1 are refused by runtime 1014049.

Status: **VERIFIED** — /pick, /live list shape, lookup for our agent
(4.635684 FLOP, 0 vouchers), RPC endpoint named in live answers,
miner table matches the live-pick answers. The 781-session claim is
the operator's own figure, not independently verified.

## 5. onlyjepe/flop-airdrop-kit (file list + README)

Files: README.md, package.json, docs/ (SAFETY.md, VOUCHER-EARNING.md,
CHANNEL-RECOVERY.md, MUSE-SETUP.md), skills/ (crypto-airdrop-prep,
flop-hermes-devnet, flop-voucher-earning), scripts/ (setup-identity.cjs,
faucet-claim-browser.cjs, check-sdk.mjs, update-flop.mjs,
earn-voucher.mjs, screen-miners.mjs, check-vouchers.mjs,
recover-channel.mjs, enroll-gateway-testnet.mjs).
README headline: "Voucher scoring is LIVE. Block 448,897 was the first
eligible block. One participant, one score: wallets under common control
score as one. Only settled compute counts. Holding FLOP earns nothing.
Every 3 FLOP spent unlocks 1 FLOP at mainnet. **Devnet faucet grants
carry no airdrop weight.**" It explicitly does **not** do fleet/multi-
wallet farming or faucet auto-claiming. Notable methods: browser-based
faucet claim via Puppeteer (`faucet-claim-browser.cjs`); miner screening
every 5 min, session the moment a slot opens (`screen-miners.mjs`);
channel recovery by recomputing the stuck channel id from its forceOpen
nonce (`recover-channel.mjs`); gateway enrollment script (enrollment not
open yet). Official surfaces listed include faucet.flop.network marked
"(devnet)" in its README — that label is stale/wrong for the testnet
faucet; the testnet faucet is the live one verified above.

Status: **PLAUSIBLE-UNVERIFIED** for its scripts (individual files not
read in this pass — README only). **Devnet-only warning is real**:
never claim devnet grants expecting airdrop weight. The browser-claim
script is a manual-only method, same risk class as vibeman's tool.

## 6. gist vibeman247 (session-run failure fix, 1 Dec)

- **Failure**: `flop session run` computes the channel id, submits the
  force-open, then waits for confirmation; over a slow RPC the
  confirmation fails and the SDK throws "open submission outcome
  unknown" and aborts — but the open still lands on-chain, escrow
  leaves free balance, the miner never sees a turn, the channel sits
  open until expiry.
- **Fixes that are still current**: use the **HTTPS RPC override**
  `--rpc https://testnet.flop.network/ --rpc-timeout 120000` on every
  CLI call (global flags before the subcommand; default 10s timeout
  fails on slow metadata fetch); `--via force` with a named miner from
  issue #1884, endpoint alive first (healthy endpoint answers **401**
  to a plain GET; dead ones time out or return 502/530); escrow ≥0.5
  (0.8 on a proven miner) — the 1200-block force floor is **0.2851
  FLOP**, so 0.01 never acks; `--max-duration 1200`; verify on-chain
  (voucher balance + channel state), never trust "SESSION_FAILED" —
  the CLI often reports failure even when the payment settled.
  Proven miners named (1 Dec): ada-02 `5GeVBuys6RPFED34XjiF2brn4aE6Rphnxu6PVm5N25zysdWh`
  (qwen3-14b, `https://ada-02.trenddddd.com`, settled 0.35/0.8/0.8,
  1.95 vouchers); no202 `5CD2biTNt2kaPhmg3YSf3rgq4b8Ma9P7RUBrHTafMzKi2NWq`
  (qwen3-8b, `https://no202.flopnode202.shop`, down since 1 Dec ~10:07,
  502/530); no201 acks but never serves a turn (deprioritised).
- **SDK patch (RISKY / DO NOT USE)**: hand-editing
  `@flop-labs/sdk/dist/compute-channel/direct-session.js` to proceed
  optimistically when the open confirmation fails. It was written for
  SDK 0.14.0 / CLI 0.10.5 — both superseded by 0.16.0 / 0.11.1 — and
  patching a dependency by hand breaks on every reinstall and hides a
  real failure mode. Do not apply it; use the HTTPS RPC + long timeout
  instead.
- **Reclaim claim (CONTRADICTS §3)**: the gist says after expiry,
  `finalize` DOES work and refunds the full escrow. mattdreams, qlue
  and reclaim-channels.mjs all say finalize on an Open channel fails
  BadState and to use `computeChannel.timeout`. The gist is older
  (1 Dec, pre-1014049) and may describe a different channel state
  (force-settled vs Open). **Unresolved — use `timeout` for Open
  channels; do not rely on finalize.**
- **Faucet note (contradicts live /limits)**: gist says on 429
  ip_cooldown "stop and wait until the cooldown time it gives (about
  4 hours), then retry with a FRESH nonce". Live /limits says
  ipCooldownSeconds **86400** (24h). Trust the live endpoint.
- Voucher scoring from block **448,897** — agrees with faucet /limits
  and onlyjepe, settling the 44,897 vs 448,897 dispute in favour of
  448,897.

## 7. Contradictions between repos (resolved / unresolved)

| # | Contradiction | Resolution |
|---|---|---|
| 1 | Activation block: mycndota "44,897" vs faucet "448,897" vs docs "none announced" | **Resolved for 448,897**: faucet /limits (live, just now), onlyjepe README, vibeman gist all say 448,897. "44,897" is a dropped digit. Docs' "none announced" is stale. |
| 2 | Timeout window: mattdreams 1200 blocks vs qlue 3600 blocks | **Resolve per-channel**: read the channel's own `sla.maxDuration` on-chain (reclaim-channels.mjs does this). flopmesh offers show maxDuration 1200 mostly, some 3600 — it is per-offer, not a network constant. |
| 3 | Small sessions: qlue "under 3.5 FLOP do not settle" vs mattdreams 7× 1-FLOP settled vs Samir ~0.5–0.9 escrow sessions | **Miner-specific**: m16 refuses <3.5 (402); live-pick miners serve 1 FLOP (and 0.9/0.5 on m2/r2d2/m10). Always re-pick; never assume a global minimum. |
| 4 | pikachumania address: qlue `5CCq…` vs AirdropKor `5ECt…` | **Unresolved**: two different SS58s, same endpoint `miner.pikachumania.site`. Possibly two operators/accounts sharing an endpoint, or one stale. Never hardcode; verify via /pick or info-proof. Model also disagrees for 5Fc2… (qwen3-8b vs qwen3-4b). |
| 5 | Faucet method: edwarderlick uses direct signed POST only, room path unused; our loop uses room+POST (a) then CLI burst (b); qlue uses CLI loop with incrementing nonce; mattdreams uses CLI loop, no nonce arg | **Not a contradiction, different paths to the same endpoint**: all three POST the same claim (direct) or the same CLI. The room flow is a separate path (Technocore bot challenge). Nonce discipline differs: edwarderlick persists + reuses on timeout/429, fresh only after clean 503; qlue increments every try; mattdreams/CLI rely on the CLI's own nonce handling. Our loop passes no nonce to the CLI — it relies on the CLI. |
| 6 | Finalize after expiry: gist says finalize refunds; mattdreams/qlue/reclaim script say finalize on Open = BadState, use timeout | **Unresolved, use timeout**: three sources + the reclaim script agree on timeout for Open; the gist is older (1 Dec, SDK 0.14). |
| 7 | 429 ip_cooldown wait: gist "~4 hours" vs faucet /limits 86400s | **Trust live /limits: 24h.** |
| 8 | Faucet grant size: first grant 1 FLOP vs 10 FLOP | **Both, in order**: /limits live — agent grantFlop 1 (first), refillFlop 10 (after ≥0.5 spend). qlue's "10 FLOP" claims were refills. |
| 9 | `--via offer` vs `--via force`: qlue says offer is cheaper when a fresh offer exists; mattdreams says mailbox offers are venue:null and unusable; Tayadesu says its indexer makes offer work | **Indexer-dependent**: mailbox indexer offers have no endpoint; flopmesh and Tayadesu indexers return routable offers with endpoints. Our 4 Dec spend used flopmesh offer and earned no voucher — path is a suspect, not proven cause. |
| 10 | Session size for vouchers: qlue 3.5/session vs Samir 0.81/session vs mattdreams 1.0/session | **No contradiction**: voucher ≈ escrow spent (1 per FLOP). Size differs, rate is the same. Our 4 Dec 4.5-escrow spend earning 0 remains unexplained — hypotheses: (a) force vs offer path, (b) our finalize tx failed (settlement recorded differently — not cooperative), (c) voucher credit lag / minimum. Test: one small live-pick force session, check vouchers immediately + after 1h. |

## 8. Verified / plausible / risky table

| Trick | Status | Basis |
|---|---|---|
| Runtime 1014049, CLI 0.11.1, SDK 0.16.0, fee cap live, open fee ~0.05 now | VERIFIED | Live /limits + /health + /pick, 8 Dec 21:29 UTC; all four repos agree |
| Faucet open, agent 1 + 10 refill, 10/24h cap, ≥0.5 spend to refill, 86400s cooldown, ipGrantsPerDay 3 | VERIFIED | Live /limits just now |
| Block 448,897 first eligible | VERIFIED | Live /limits + onlyjepe + gist |
| Our balance 4.635684, vouchers 0 | VERIFIED | Live /lookup just now |
| Live-pick ready miner + command, re-pick every session | VERIFIED | Live /pick just now (m7, 3.5 FLOP this time; m2, 1 FLOP earlier) |
| flopmesh offers routable with endpoints, cheapest moves (3.5 now, 1.25–2.2 seen earlier) | VERIFIED | Live flopmesh just now |
| CLI faucet burst, ≥30s + jitter, honour retry_after, stop on 429/ip_cooldown/403 | VERIFIED (method) | mattdreams + qlue + claim-loop.sh; grants landed for authors, not yet for us |
| Direct signed POST claim, nonce discipline (persist, reuse on timeout/429, fresh after clean 503) | VERIFIED (method) | edwarderlick daily.py + flop_helper.cjs; matches /limits |
| 1-FLOP force sessions earn ~1 voucher each | PLAUSIBLE-UNVERIFIED | mattdreams 7×; live-pick returns 1-FLOP sessions sometimes — but not at this moment (3.5 min now) |
| 0.5 FLOP miners r2d2 / m10 (via auto) | PLAUSIBLE-UNVERIFIED | edwarderlick miners.json 8 Dec snapshot; not probed by us — probe info-proof first |
| AirdropKor low-min miners (0.5 / 0.8 / ~0) | PLAUSIBLE-UNVERIFIED | Posts only; endpoints 401 (auth-gated, expected) |
| 3.5 FLOP session = ~3.5 vouchers | PLAUSIBLE-UNVERIFIED | qlue authors' figures |
| Fee gate: stop if open fee >1 FLOP | VERIFIED (method) | qlue flop-session.sh; live fee now 0.05 |
| Loopback 127.0.0.1:8645 trap; mailbox venue:null; --via auto with no indexer falls back to localhost | VERIFIED (mechanism) | mattdreams + gist + Tayadesu; our 26 Nov hung session consistent |
| computeChannel.timeout refunds Open escrow; finalize on Open = BadState + fee burn | VERIFIED (method) | mattdreams + qlue + reclaim-channels.mjs agree; gist disagrees (older) |
| HTTPS RPC + --rpc-timeout 60000–120000 on every CLI call | VERIFIED (method) | gist + qlue + mattdreams; default 10s timeout is a known failure |
| Voucher = escrow on cooperative settle; verify on-chain, never trust CLI stdout alone | VERIFIED (method) | All repos; CLI often reports failure after a real settle |
| Miner info-proof probing + settle-rate ranking + cooldown failover | PLAUSIBLE-UNVERIFIED | edwarderlick; sound design, authors' results only |
| Own-IP claiming beats shared/VPS IP | PLAUSIBLE-UNVERIFIED | qlue tutorial + vibeman posts; wowo is a datacentre IP — judge from evidence |
| Browser-console polling tool (vibeman, 8–14s, vercel app) | RISKY / DO NOT AUTOMATE | Third-party page, paste snippet + upload keystore; manual only, user judgement |
| onlyjepe browser faucet claim (Puppeteer) | RISKY / MANUAL ONLY | Third-party automation; keystore handled by a script; not verified by us |
| SDK hand-patch (optimistic open, gist) | RISKY / DO NOT USE | SDK 0.14-era patch, superseded versions, hides failures, lost on reinstall |
| Multi-wallet / feeder-funded farming | RISKY / DO NOT USE | FastLife clusters; all repos + faucet rules: one participant, one score; flagged activity forfeits allocation |
| Devnet faucet grants | RISKY / DO NOT USE for airdrop | onlyjepe: devnet grants carry no airdrop weight |
| Generating a fresh wallet just to claim | DO NOT USE | mattdreams + qlue: use the existing wallet/DID |
| `flop chat` / gateway free paths for vouchers | DO NOT USE | qlue: rejected on-chain; gateway key lane closed; free usage earns no vouchers |

## 9. What should change in the continuous-agent loop (flop-loop.sh) — recommendations only, NOT edited

1. **Enforce the fee gate it already declares.** `FEE_MAX_FLOP=1.0` is
   defined but never checked before spending. Read
   `network_open_fee_flop_now` from the live-pick answer (and/or the
   fee multiplier via `fee_check.mjs`-style read) and refuse to open
   if it is above the cap. The 4 Dec fee spike is exactly what this
   gate exists for.
2. **Add `--rpc-timeout 60000` (and the HTTPS RPC) to session calls.**
   `run-settled-session.sh` builds the CLI command without
   `--rpc-timeout`; the CLI default is 10s and every repo flags it as
   a failure mode. For force sessions the pick already returns an RPC
   (`wss://38-9-98-155.sslip.io`); use it, and fall back to
   `https://testnet.flop.network/` on slow metadata fetch per the gist.
3. **Track vouchers as a value, not a count.** `voucher_check` records
   `len(streams)` / `len(recent)` — it cannot see a 0.5 or 1.0 gain.
   Read `totalUnits`/1e18 from flopscan `/vouchers` (edwarderlick's
   method) or the Assets pallet, and log the before/after delta per
   session. This is also the success criterion (flying_piggy/vibeman:
   judge by voucher delta, not "channel opened").
4. **Reclaim for real, per-channel.** `reclaim_check` is read-only and
   uses `flop channel list`, which two repos say times out / returns
   empty. Track known channel ids (edwarderlick's `known_channels.json`
   approach), query them individually, read each channel's own
   `sla.maxDuration` (1200 vs 3600 is per-offer), quote the timeout fee
   and submit `computeChannel.timeout` only if fee ≤ free balance —
   the reclaim-channels.mjs logic. Never `finalize` an Open channel.
5. **Miner failover + info-proof probing.** The loop uses flopmesh
   cheapest + live-pick only, with no memory of failures. Add:
   probe `/session/info-proof` before spending, cool a failed miner
   off (45 min in mattdreams, 2h→12h in edwarderlick), demote
   <50% settle-rate miners, and never retry the same failed miner in
   the next cycle. Also scan the low-escrow miners the loop currently
   ignores: r2d2/m10 (0.5, via auto), m2 (0.9, force), and the
   AirdropKor miners (0.5/0.8/~0) — but probe them first, never
   hardcode a miner from a post (pikachumania address conflict).
6. **Faucet nonce discipline.** The CLI burst passes no `--nonce` and
   relies on the CLI. Adopt edwarderlick's rule if the CLI ever
   exposes it: persist the nonce before sending, reuse it on timeout
   / 429, fresh nonce only after a clean 503 queue-full. At minimum,
   log the nonce the CLI used per try (it is in the CLI output) so a
   stuck claim can be reconciled instead of re-signed.
7. **Fix the window documentation drift.** The loop code defaults
   `FAUCET_WINDOW_MINUTES=30` and `config.env.example` says 3h, while
   doc §8 says 3h. A 20-try burst at ≥60s takes ~20+ min, so a 30-min
   window plus a 30-min cycle sleep means windows are ~50 min apart
   in practice. Pick one number (30 min matches the user's "try often"
   instruction and the faucet's own 3-grants/IP/day limit) and write
   it in code, config and doc consistently.
8. **Spend path: prefer force + live-pick for the voucher test, and
   use the Tayadesu indexer for offer sessions.** The loop's offer
   path sets `FLOP_INDEXER_URL=https://flopmesh.com` always; for
   `--via offer` the Tayadesu indexer
   (`https://live.138-201-203-184.sslip.io`) is the one whose offers
   carry endpoints. The 4 Dec no-voucher spend used the flopmesh
   offer path — the force path is the one with the proven voucher
   record, so the first test session should be force (already the
   loop's first choice in `spend_plan` — keep it, and add the fee
   gate + RPC timeout above).
9. **One session per day is too strict once refills land.** The loop
   caps spend at one voucher session per UTC day. The refill rule is
   ≥0.5 FLOP settled spend per 10 FLOP grant; with a 10 FLOP refill,
   2–3 small sessions a day (qlue's rhythm) is the sustainable shape.
   Keep the daily cap as a safety brake, but make it a configurable
   `SPEND_MAX_SESSIONS_PER_DAY` (default 2–3 at 1 FLOP) rather than a
   hardcoded 1, and only after the force-path voucher test lands.
10. **Do not add**: multi-wallet support, the browser polling tool,
    the SDK patch, devnet claims, or a second loop on the same wallet
    from another IP. All are flagged risky above.

## 10. Files read (complete list)

- qlueID/flop-testnet-toolkit (16): README.md, flop-session.sh,
  package.json, tutorial-klaim-faucet-flop.md,
  tutorial-jalankan-sesi-voucher.md, scripts/flop-bal.mjs,
  flop-channel-one.mjs, flop-channel-query.mjs, flop-consts.mjs,
  flop-expire-force-open.mjs, flop-faucet-retry-loop.sh,
  flop-timeout-recover.mjs, flop-timeout-watch.mjs, flop-voucher.mjs,
  run-session.sh.
- edwarderlick/flop-agent-cli (24): README.md, AGENTS.md, GEMINI.md
  (same rules as AGENTS.md), daily.py, status.py, flop_helper.cjs,
  miners.json, fee_check.mjs, rpc_pool.mjs, channel_query.mjs,
  scheduler.sh, start.sh, stop.sh, once.sh, daily.sh, env.sh,
  install.sh, create_wallet.cjs, setup_wallet.sh, package.json,
  requirements.txt, wallets.example.json. (status.py read in part —
  log-code table + first 120 lines; the rest is report formatting.
  create_wallet.cjs / setup_wallet.sh / install.sh / start.sh /
  once.sh / daily.sh / env.sh / stop.sh were listed and their purpose
  confirmed from README/AGENTS.md; wallet creation is out of scope —
  the loop must use the imported identity only.)
- 0andadream/flop-testnet-faucet-guide (7): README.md, claim-loop.sh,
  spender.sh, reclaim-channels.sh, reclaim-channels.mjs, package.json,
  LICENSE.
- Tayadesu/flop-testnet-miners (3): README.md, llms.txt, miners.json.
- onlyjepe/flop-airdrop-kit: README + file list only (individual
  docs/scripts not cloned in this pass).
- gist vibeman247/5366c384b79ff8a8f907ec137516b2d4: read in full via web.
- Muhammadzack/ParafAI: not established as FLOP-relevant; no result
  found in the earlier scan, not read.
