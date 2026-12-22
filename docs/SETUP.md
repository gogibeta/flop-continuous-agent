# Setup + operations

## Install (turnkey)

Prerequisites: Linux x86_64, tmux, node 22 + npm, python3, curl, and a C toolchain for the musl build (`cc`/`gcc`, `pkg-config`, `musl-gcc` — Debian/Ubuntu: `apt install build-essential musl-tools pkg-config`). Setup checks these up front and fails with the install command instead of a linker error.

Long setup? Run it in tmux with logging so a disconnect can't kill it: `tmux new -s flop-setup 'bash setup.sh 2>&1 | tee setup.log'`.

Add an agent later: raise `AGENT_COUNT` (and optionally set `AGENT_NN_NAME` for the dashboard display name) in `.env`, re-run `bash setup.sh` — existing keystores/state/names are never overwritten. Migration drift (per-agent mode flags, placeholders, missing names) is reported as warn-only `MIGRATION WARN` lines in self-test/setup output; warnings never block setup.
Rust is installed by setup via rustup if cargo is missing.

```bash
git clone https://github.com/gogibeta/flop-continuous-agent.git
cd flop-continuous-agent
cp .env.example .env
# edit .env (see below), then:
bash setup.sh
```

## .env — the only place you add keys

| Field | Meaning |
|---|---|
| `DASHBOARD_PASSWORD` | Required. Only a salted SHA-256 hash is stored. |
| `AGENT_COUNT` | Default 10 (daemon discovers flop-agent + flop-agent-02..10). |
| `FLEET_ROOT` | Default `/opt`. |
| `AGENT_NN_KEYSTORE_FILE` + `AGENT_NN_PASSWORD` | Import an existing wallet per agent, or leave empty to generate a fresh ed25519 wallet (random password, mode 600). |
| `PROXIES` / `PROXIES_FILE` | Optional, faucet-claim only, `user:pass@host:port` per line, no scheme. |
| `FLOP_RPC_URL` | Default PublicNode testnet RPC. |
| Guards | `MAX_SPENDS_PER_DAY=24`, `SPEND_MAX_ESCROW_FLOP=2.5` default, `AGENT_NN_ESCROW_CAP_FLOP` per-agent override (<=27 ceiling, effective only on funded SDK path; adaptive sizing normally far below), `MIN_FREE_RESERVE_FLOP=1.2`, `FEE_MAX_FLOP=1.0` (CLI), optional per-agent `AGENT_NN_SDK_FEE_MAX_FLOP` (<=1.38) + `AGENT_NN_SDK_MAX_MULT` (<=110, #118) for funded SDK agents — defaults conservative 1.0/85, hard-bounded in code. Escrow sizing is adaptive: identified compute value (catalog paid-rate x token Gn) +2.5%, bounded by cap/affordability/live-min buffer; a regime detector from own settled voucher deltas collapses sizing to measured value if vouchers stop equalling escrow. Chosen escrow + reason logged per session (`sizing=adaptive[...]`). |

`.env` is gitignored. Never commit it.

## What setup does

1. Builds `flop-fleetd` (musl static) to `$FLEET_ROOT/flop-rust/`.
2. Installs/upgrades official `@flop-labs/cli@0.13.0` (SDK 0.18.0,
   required for runtime 1014058; older pins refuse
   RUNTIME_INCOMPATIBLE, #121) + polkadot claim-deps into
   agent-01, symlinked to the other agents. Pin-checked after
   install; a version mismatch aborts setup.
3. Creates each agent dir: `keys/` (700; keystore/password/identity
   600), `state/`, `logs/`, `sessions/`, `dashboard/`, bridge
   scripts, `frontend/dashboard.py`, per-agent `run-loop.sh` env,
   mode flags (faucet native, reclaim shadow, low-balance on).
4. Writes proxies (600) + dashboard password hash (600).
5. Starts tmux: `flop-rust`, `flop-dash` (8080), `flop-dash-pub`
   (27117), `flop-watchdog`. Verifies unauthenticated `/` returns 401 with the login page (no data, no Basic popup) and `/login` returns 200.

Idempotent: existing keystores/state are never overwritten.
Dry test without touching a live system:
`SETUP_DRY_RUN=1 FLEET_ROOT=/tmp/flop-test bash setup.sh`

## Operations

- Dashboard: http://127.0.0.1:8080/ (user `flop`). Put your domain
  or reverse proxy in front of the public dashboard port for public access. Login is an in-page form (httpOnly SameSite cookie, logout, rate limit); Basic Auth is fallback only.
- Restart: `bash /opt/flop-rust/start-rust.sh` (idempotent).
  Watchdog revives dead services every minute.
- Logs: `flop-agent/logs/flop-rust-<date>.log`,
  per-agent `logs/flop-loop-<date>.jsonl`.
- Faucet: claims are automatic. Fresh wallet = 5 FLOP starter (live 17 Dec, was 1; locked existing wallets unproven, never probed with test claims);
  first settled session (miner receives >=0.425, escrow >=0.5)
  unlocks refill `max(10, 2x settled)`, cap 1000/day, 24h cooldown.
  Queue-busy/429 responses are normal; nonce rules are handled.
- Auto-escalation ladder (default, 18 Dec 2026 #95):
  `echo auto > <agent>/state/multi_turn_mode` (setup default;
  missing/`on`/invalid also mean auto). Rung state lives in
  `state/escalation.json` (rungs turns/duration/targetGn:
  0:4/2400s/7.5M, 1:5/2400s/9.375M, 2:8/3600s/10M,
  3:12/3600s/15M, 4:16/3600s/20M full-context ~40k;
  5:24/3600s/25M, 6:30/3600s/40M); clean
  settles step up, settle-stage failures step down 2,
  turn-stage down 1, never-ack/preopen never move it. Seed a
  rung only with recorded proof (edit `rung` + `seed_reason`).
  Manual override: `echo canary17 > .../multi_turn_mode`
  (any N 2..128); rollback: `echo off > ...` (single-turn) or
  back to `auto`.
- Fees: spends refuse at >=49x multiplier / fee >1.0 (CLI path)
  or above the per-agent SDK ceiling / fee gate (funded SDK
  path; defaults 85x/1.0, live funded 110x/1.38 #118, above 110x skip zero-burn) without burning
  attempts; missing multiplier data refuses fail-closed.
  Low-balance wallets wake at fee <=0.24 and always stay CLI.
- Session-open mode: default `cli`. Funded agents (balance >=3)
  may use the SDK-direct bridge:
  `echo sdk > /opt/flop-agent/state/session_open_mode` (per agent;
  env `FLOP_SESSION_MODE` is the fallback, flag wins), plus
  per-agent `SDK_MAX_MULT` / `SDK_FEE_MAX_FLOP` in that agent's
  `run-loop.sh` (setup: `AGENT_NN_SDK_MAX_MULT` /
  `AGENT_NN_SDK_FEE_MAX_FLOP`). Instant rollback:
  `echo cli > .../state/session_open_mode`.
- Automatic refund/reclaim (every discovered agent): per-cycle
  + hourly scan. Per-channel rule: quoted fee <= 50% of THAT
  channel's escrow; cumulative fees <= 50% of escrow recovered
  this run + balance cap (funded timeout-scaled reserve
  `min(0.85*free, max(1.2, 0.015016*mult))`, below-3 relief
  `0.99*free`) — partial reclaim submits passing channels and
  skips failing ones (#123). At 100x fee ~1.50 exceeds 50% of
  typical escrows, so submitted=0 until a dip is CORRECT;
  `state/reclaim_queue.json` recovery_state states the cap and
  dip triggers (first channel / all channels). Own fee only,
  no subsidy. Native reclaim spec pin 1014058 verified against
  live metadata (pallet 103, calls 4/5/11, tx 2 unchanged);
  mode flag `state/reclaim_native_mode` = node/shadow/native.
- Backup: copy each agent's `keys/` somewhere safe. Generated
  passwords are never shown; lose the box, lose the wallets.
- Multi-wallet warning: >1 wallet only for distinct real people.
  Common-control wallets are scored as one participant.

## Wallet lifecycle threshold modes (17 Dec 2026)

`BalanceMode` is resolved **once per agent cycle** from the mode
balance (free balance + known locked escrow) and persisted to
`state/balance_mode.json`; spend, scan, sniper and dashboard all
read that one resolution. Unknown locked-escrow amounts freeze
downgrades (the true balance may be higher); the funded-sdk
hard-off below 3.0 always fires. `refill_unlocked` keeps its
current graduated behaviour, named explicitly in the mode logic:
low-balance bootstrap sizing turns off and the faucet refill is
claimable.

| Mode | Enter | Exit | Effective caps |
|---|---|---|---|
| `dip-queue` | mode balance < 0.90 | >= 1.10 | escrow <=2.5, fee <=1.0, refuse >=49x; fee-dip sniper wakes **all** dip-queue agents |
| `bootstrap` | 0.90-3.0 | <0.90 or >=3.0 | 0.5 floor / 0.6 prefer sizing, CLI, cap 2.5, fee 1.0, refuse >=49x |
| `funded-cli` | >= 3.0 | < 2.60 | cap 2.5, fee 1.0, refuse >=49x |
| `funded-sdk` | >= 3.0 **and** `FUNDED_SDK_APPROVED=1` in the agent's own `run-loop.sh` **and** `state/session_open_mode=sdk` | hard-off below 3.0 exactly | cap <=27, fee <=1.38, ceiling <=110x — only in this mode |

Balance alone never grants funded-sdk: a friend at 50 FLOP with
approved=0 stays `funded-cli` forever until a human approves.
Approval defaults to 0 (`AGENT_NN_FUNDED_SDK_APPROVED` in `.env`);
the live fleet sets it only for agent-01/06. A daemon-process
`FLOP_SESSION_MODE`/`FUNDED_SDK_APPROVED` can no longer leak into
every agent — both are read from each agent's own `run-loop.sh`
only. Dashboard/status show mode, effective caps and next
threshold per agent.

Onboarding: a fresh **generated** wallet gets
`onboarding_stage=starter`; its first session is bootstrap-sized
(0.5/0.6, CLI) until first settle, then auto mode by balance.
Imported/existing wallets are `graduated`.

**Rule verdict — keep stuck wallets.** Never delete or replace a
wallet/keystore: the starter grant (5 FLOP) is first-time
zero-balance only, and common-control grouping makes rotation a
rules risk. Replacement is archive-only (old wallet kept,
read-only) and requires **written FLOP Labs OK + the wallet
owner's consent** first. No transfers between fleet wallets.
