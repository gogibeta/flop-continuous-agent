# Setup + operations

## Install (turnkey)

Prerequisites: Linux x86_64, tmux, node 22 + npm, python3, curl.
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
| Guards | `MAX_SPENDS_PER_DAY=24`, `SPEND_MAX_ESCROW_FLOP=2.5` default, `AGENT_NN_ESCROW_CAP_FLOP` per-agent override (<=5, effective only on funded SDK path), `MIN_FREE_RESERVE_FLOP=1.2`, `FEE_MAX_FLOP=1.0` (CLI), optional per-agent `AGENT_NN_SDK_FEE_MAX_FLOP` (<=1.25) + `AGENT_NN_SDK_MAX_MULT` (<=100) for funded SDK agents — defaults conservative 1.0/85, hard-bounded in code. Escrow sizing is adaptive: identified compute value (catalog paid-rate x token Gn) +2.5%, bounded by cap/affordability/live-min buffer; a regime detector from own settled voucher deltas collapses sizing to measured value if vouchers stop equalling escrow. Chosen escrow + reason logged per session (`sizing=adaptive[...]`). |

`.env` is gitignored. Never commit it.

## What setup does

1. Builds `flop-fleetd` (musl static) to `$FLEET_ROOT/flop-rust/`.
2. Installs/upgrades official `@flop-labs/cli@0.12.2` (SDK 0.17.2,
   required for runtime 1014057) + polkadot claim-deps into
   agent-01, symlinked to the other agents. Pin-checked after
   install; a version mismatch aborts setup.
3. Creates each agent dir: `keys/` (700; keystore/password/identity
   600), `state/`, `logs/`, `sessions/`, `dashboard/`, bridge
   scripts, `frontend/dashboard.py`, per-agent `run-loop.sh` env,
   mode flags (faucet native, reclaim shadow, low-balance on).
4. Writes proxies (600) + dashboard password hash (600).
5. Starts tmux: `flop-rust`, `flop-dash` (8080), `flop-dash-pub`
   (27117), `flop-watchdog`. Verifies dashboard returns 401.

Idempotent: existing keystores/state are never overwritten.
Dry test without touching a live system:
`SETUP_DRY_RUN=1 FLEET_ROOT=/tmp/flop-test bash setup.sh`

## Operations

- Dashboard: http://127.0.0.1:8080/ (user `flop`). Put your domain
  or reverse proxy in front of port 27117 for public access.
- Restart: `bash /opt/flop-rust/start-rust.sh` (idempotent).
  Watchdog revives dead services every minute.
- Logs: `flop-agent/logs/flop-rust-<date>.log`,
  per-agent `logs/flop-loop-<date>.jsonl`.
- Faucet: claims are automatic. Fresh wallet = 5 FLOP starter (live 17 Dec, was 1; locked existing wallets unproven, never probed with test claims);
  first settled session (miner receives >=0.425, escrow >=0.5)
  unlocks refill `max(10, 2x settled)`, cap 1000/day, 24h cooldown.
  Queue-busy/429 responses are normal; nonce rules are handled.
- Fees: spends refuse at >=49x multiplier / fee >1.0 (CLI path)
  or above the per-agent SDK ceiling / fee gate (funded SDK
  path; defaults 85x/1.0, live funded 100x/1.25) without burning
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
- Automatic refund/reclaim (all 10): per-cycle + hourly scan.
  Funded budget cap = `min(0.85*free, max(1.2, 0.015016*mult))`;
  below-1 dip queue auto-submits at/below
  `min(5.5, 0.85*bal/0.015016)`x when the quoted fee fits
  `0.85*balance` (sniper wake; queue in
  `state/reclaim_queue.json`, authoritative list
  `known_channels.json`). Own fee only, no subsidy. Native
  reclaim stays `shadow` (Node bridge submits) until a locked
  below-1 friend canaries live submit at a dip; mode flag
  `state/reclaim_native_mode` = node/shadow/native per agent.
- Backup: copy each agent's `keys/` somewhere safe. Generated
  passwords are never shown; lose the box, lose the wallets.
- Multi-wallet warning: >1 wallet only for distinct real people.
  Common-control wallets are scored as one participant.
