# Migrating from the old shell version to the Rust fleet

For existing users of the previous shell-loop system
(`flop-loop.sh` + `faucet-loop.sh` + `fee-sniper.sh` + `watchdog.sh`
in tmux, 25 sessions for 10 agents). The Rust daemon
(`flop-fleetd`, 5 tmux sessions) reads the **same agent directories,
state files, wallets and proxies** — migration does not move funds,
does not create new wallets, and does not reset attempts or faucet
nonces. Written for a human or an AI agent following step by step.

## What changes, what stays

| | Shell version | Rust version |
|---|---|---|
| Agent dirs | `/opt/flop-agent`, `/opt/flop-agent-02..10` | **same** |
| Keystores/passwords/identity | `keys/agent-NN.json`, `.password`, `.identity` | **same, untouched** |
| State/logs/sessions | `state/`, `logs/`, `sessions/` | **same files, same names** |
| Proxies | `flop-agent/proxies.txt` (symlinked) | **same** |
| Dashboard | port 8080/27117, user `flop`, `.dashboard_pw_hash` | **same hash, same ports** |
| Processes | 25 tmux (10 loops + 10 faucet + sniper + watchdog + 2 dash + tailscale) | 5 tmux (`flop-rust`, `flop-dash`, `flop-dash-pub`, `flop-watchdog`, tailscaled) |
| Faucet signing | Node script per shot | native Rust (Node fallback kept) |
| CPU / RAM (10 agents) | ~1.23 vCPU, ~1.7 GB | ~0.3-0.5 vCPU, ~200 MB |
| Guards | 24/day default (live override 200), per-agent escrow cap 2.5 default (<=27 funded SDK only), reserve 1.2, fee cap 1.0 CLI / <=1.38 funded SDK, ceiling 49x CLI / <=110x funded SDK, breaker 3 fails/600s | **hard-bounded in code** |

## Step 0 — Prerequisites

Linux x86_64 box where the shell fleet runs, with `tmux`, `node` 22
+ `npm`, `python3`, `curl`, and the official CLI already installed
at `/opt/flop-agent/cli` (`@flop-labs/cli@0.13.0`, SDK 0.18.0, runtime 1014058). Rust is
installed by setup via rustup if cargo is missing.

## Step 1 — Backup everything first (all means all)

```bash
sudo tar czf ~/flop-backup-$(date -u +%Y%m%dT%H%M%SZ).tar.gz \
  /opt/flop-agent /opt/flop-agent-02 /opt/flop-agent-03 \
  /opt/flop-agent-04 /opt/flop-agent-05 /opt/flop-agent-06 \
  /opt/flop-agent-07 /opt/flop-agent-08 /opt/flop-agent-09 \
  /opt/flop-agent-10
chmod 600 ~/flop-backup-*.tar.gz
tar tzf ~/flop-backup-*.tar.gz | head   # verify it lists
```

This includes keystores, passwords, env, state, logs and proxies.
Keep it private, never commit it. Verify a restore listing before
continuing — this archive is your rollback point.

## Step 2 — Note current state

Record for comparison after migration (dashboard or state files):
each agent's balance, vouchers, attempts today
(`state/spend_count_today`), and that the dashboard answers 401
unauthenticated:

```bash
curl -s -o /dev/null -w '%{http_code}\n' http://127.0.0.1:8080/
tmux ls
```

## Step 3 — Get the Rust system

```bash
git clone https://github.com/gogibeta/flop-continuous-agent.git
cd flop-continuous-agent
cp .env.example .env
```

Edit `.env`:
- `FLEET_ROOT=/opt` (where your existing agent dirs live)
- `AGENT_COUNT=10`
- `DASHBOARD_PASSWORD=` your existing dashboard password
  (setup regenerates the same-format hash; or skip — see step 5)
- Wallet fields: **leave all `AGENT_NN_*` empty.** Setup never
  overwrites an existing keystore, so your wallets are kept as-is.
- `PROXIES`/`PROXIES_FILE`: leave empty to keep your existing
  `proxies.txt` untouched.

## Step 4 — Stop the shell loops (no session running)

Wait until no session is in flight (dashboard shows no active
session; no `run-settled-session` process), then:

```bash
tmux kill-session -t flop-watchdog   # watchdog FIRST, or it revives loops
for s in $(tmux ls -F '#{session_name}' | grep -E '^flop-(loop|faucet|sniper)'); do
  tmux kill-session -t "$s"
done
tmux kill-session -t flop-dash; tmux kill-session -t flop-dash-pub
tmux ls   # only tailscaled (if any) should remain
```

Do not delete any agent directory, state file or tmux log.

## Step 5 — Install Rust + migrate state

```bash
bash setup.sh
```

Setup is idempotent and migration-safe: it builds `flop-fleetd` to
`/opt/flop-rust/`, keeps every existing keystore/password/identity/
state/proxy file, copies the bridge scripts + `frontend/dashboard.py`
into each agent dir, writes mode flags (`faucet_native_mode=native`,
`reclaim_native_mode=shadow`, low-balance bootstrap on), regenerates
per-agent `run-loop.sh` env from your existing identity, and starts
the 4 Rust tmux sessions. Faucet nonces, attempt counters, miner
blacklists and known channels carry over in the same state files.

Alternative if you already have the binary:
`bash agent/rust-fleet/deploy/migrate-to-rust.sh` (same safe order:
watchdog first, drain bridges, start Rust, verify).

## Step 6 — Verify

```bash
tmux ls
# expect: flop-rust, flop-dash, flop-dash-pub, flop-watchdog (+tailscaled)
curl -s -o /dev/null -w '%{http_code}\n' http://127.0.0.1:8080/        # 401
curl -s -o /dev/null -w '%{http_code}\n' http://127.0.0.1:27117/       # 401 login page, no data
curl -s -o /dev/null -w '%{http_code}\n' http://127.0.0.1:27117/login  # 200 login form
tail -f /opt/flop-agent/logs/flop-rust-$(date -u +%F).log
```

Check against step 2: balances/vouchers unchanged, attempts today
unchanged (refusals at high fee must burn zero attempts), all 10
agents cycling, faucet shots continuing with nonce preserved
(queue-busy retries keep the same nonce), dashboard tabs load with
your password. First settled session after migration should show
as a voucher-unit delta — judge by that, never by exit code.

## Step 7 — Rollback (if anything looks wrong)

```bash
bash /opt/flop-rust/rollback-to-shell.sh
```

This stops the Rust daemon and restores the shell tmux fleet from
the scripts still in each agent dir. State files are shared, so
attempts/nonces/balances carry back with no loss. Worst case,
restore the step-1 backup archive. Re-migrate anytime with
`bash setup.sh` or `migrate-to-rust.sh`.

## Notes

- Session open uses the official Node CLI by default; funded
  agents can opt into the SDK-direct bridge (`run-session-sdk.mjs`,
  `maxFeeMultiplierRaw` = per-agent `SDK_MAX_MULT`, default 85x,
  max 110x #118, fee gate `SDK_FEE_MAX_FLOP` <=1.38 funded-only) via
  `state/session_open_mode` = `sdk`
  (write `cli` for instant rollback). Faucet
  signing and reclaim construction are native Rust. Reclaim live
  submit stays `shadow` until a fee dip proves it — flip
  `state/reclaim_native_mode` to `native` per agent when ready,
  or write `node` to any mode flag for instant per-agent rollback.
- Guards are hard-bounded: attempts >200 (default 24, live
  override 200), escrow per-agent cap >27, CLI fee cap >1.0, SDK fee cap >1.38 or SDK
  ceiling >110x are refused by the daemon. Automatic reclaim:
  funded budget is the timeout-scaled reserve cap; below-1
  agents queue and auto-submit at their affordable dip.
- Multi-wallet: >1 wallet only for distinct real people;
  common-control wallets are scored as one participant.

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

## Migration warn-only report

`flop-fleetd self-test` (and setup) prints `MIGRATION WARN:`
lines for per-agent drift: missing/invalid `session_open_mode` /
`faucet_native_mode` / `reclaim_native_mode`, funded approval vs
session mode mismatch, SDK caps configured without approval,
missing `state/agent_name`, bridge/dashboard files still carrying
identity placeholders, known channels missing escrow/deadline,
`AGENT_COUNT` vs discovered-dir mismatch, missing dashboard hash.
Warnings never fail self-test or setup — fix at leisure, re-run.
Dashboard auth expectation: unauthenticated `/` = 401 login
page (no Basic popup, no data), `/login` = 200, `/api/*` = 401.
