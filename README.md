# FLOP Rust fleet — multi-wallet continuous agents (turnkey)

Rust daemon (`flop-fleetd`) running up to **10 FLOP testnet wallets**
automatically: faucet claims (native Rust signing), fee-dip sniper,
voucher sessions via the official `@flop-labs/cli`, reclaim, watchdog
revival, and a password-protected dashboard with a tab per agent.
This is the exact system running live since 14 Dec 2026
(CPU ~0.3-0.5 vCPU, RAM ~200 MB for all 10 agents).

## Quickstart — only add your keys in env

Prerequisites: Linux x86_64, `tmux`, `node` 22 + `npm`, `python3`,
`curl`. (Rust is installed automatically by setup if missing.)

```bash
git clone https://github.com/gogibeta/flop-continuous-agent.git
cd flop-continuous-agent
cp .env.example .env
# edit .env: set DASHBOARD_PASSWORD, and for each wallet either
#   - import: AGENT_NN_KEYSTORE_FILE=/path/to/keystore.json + AGENT_NN_PASSWORD=...
#   - or leave empty: setup generates a fresh wallet for you
bash setup.sh
```

That's it. Setup builds the Rust daemon, installs the official CLI,
creates `flop-agent` + `flop-agent-02..10` (keys mode 600, never
overwritten), writes all config, and starts daemon + dashboards +
watchdog in tmux. From then on everything is automatic:

- **Faucet claims** shoot continuously per wallet (native Rust
  signing, queue-busy nonce rules, proxy rotation if you configured
  proxies in `.env`). Fresh wallets receive the 5 FLOP starter grant (live 17 Dec, was 1; existing locked wallets' eligibility for the larger starter is unproven — no test claims are fired to probe it),
  settle a first session via the low-balance path, and unlock
  refills (`max(10, 2x settled spend)`, cap 1000/day).
- **Earning**: sessions only inside the guards — max 24 attempts/day,
  per-agent escrow cap 2.5 FLOP default (funded SDK agents may be
  configured to 5; adaptive sizing identifies compute value from
  network paid-rate x token Gn, +2.5% margin, bounded by cap),
  reserve 1.2 (timeout-scaled at high multiplier), open-fee cap 1.0
  (funded SDK path: per-agent up to 1.25), fee <=50% of escrow,
  refuse before burning an attempt at >=49x fee multiplier on the
  CLI path (CLI refuses opens above 50x) or above the per-agent
  SDK ceiling (default 85x, max 100x) on the funded SDK-direct
  path (below), miner != agent always.
- **Funded SDK-direct open (per-agent ceiling, default 85x, max 100x)**: `@flop-labs/cli` 0.12.2 has no
  flag to raise the SDK's default 50x ceiling, so funded agents
  (balance >=3, never low-balance) can opt into
  `agent/bridges/run-session-sdk.mjs`, which calls the official
  `@flop-labs/sdk` `runDirectSession` with the identical session
  object plus `maxFeeMultiplierRaw = SDK_MAX_MULT` from the agent's
  own `run-loop.sh` (default 85x; live funded agents set 100x +
  `SDK_FEE_MAX_FLOP=1.25`, user-approved 16 Dec 2026; hard bounds
  100x/1.25 in daemon+wrapper+bridge; 0/disabled is never used).
  CLI/friends/low-balance keep fee cap 1.0 and the >=49x refusal
  whatever their run-loop says — funded caps are per-agent and
  effective only when balance >=3 and not low-balance. Enable per agent: `echo sdk > <agent>/state/session_open_mode`
  (env `FLOP_SESSION_MODE=sdk` also works; flag wins). Rollback is
  instant: `echo cli > <agent>/state/session_open_mode`. All other
  guards otherwise unchanged (per-agent escrow cap, fee <=50% escrow,
  reserve 1.2 — raised to cover a timeout reclaim at the current
  multiplier when that exceeds 1.2). Missing/stale multiplier data
  refuses fail-closed on every path; a proven pre-open ceiling
  refusal refunds the counted attempt.
- **Fee-dip sniper** wakes low-balance wallets when the open fee
  falls to <=0.24 so fresh wallets can afford their first settle.
- **Reclaim / automatic refund** (all 10 agents): per-cycle
  known-channel reclaim + hourly stranded scan auto-submit
  `computeChannel.timeout`/`expire_force_open`/`finalize` for
  lost/expired channels. Funded budget = timeout-scaled reserve
  cap `min(0.85*free, max(1.2, 0.015016*mult))` (1.5016 at 100x)
  so a refund is not blocked at high multiplier. Below-1 agents
  use the dip queue: persistent `known_channels.json` +
  `state/reclaim_queue.json`, sniper wake, auto-submit only when
  the quoted fee fits `0.85*balance` (threshold
  `min(5.5, 0.85*bal/0.015016)`x). Each agent pays its own fee —
  no subsidy/third-party payment. Submitted-unknown is tracked,
  never blind-retried.
- **Dashboard**: http://127.0.0.1:8080/ (user `flop`, your password);
  public port 27117 for your domain/reverse proxy.
- **Restart**: `bash /opt/flop-rust/start-rust.sh` (idempotent).
  The watchdog revives dead services automatically.

> Wallets: use >1 wallet only for distinct real people. FLOP groups
> wallets under common control as one participant — 10 wallets for
> one person risks allocation forfeiture. Back up `keys/` +
> `.password` files: they exist only on your box.

## Layout

| Path | What |
|---|---|
| `setup.sh`, `.env.example` | Turnkey install: env keys in, running fleet out |
| `agent/rust-fleet/` | Rust source (`flop-fleetd`): daemon, faucet, sniper, watchdog, dashboard server, reclaim |
| `frontend/dashboard.py` | Dashboard frontend source (HTML/CSS/JS generation) |
| `agent/bridges/` | Node bridges the daemon still calls: session open (official CLI wrapper + funded SDK-direct bridge (<=100x)), faucet fallback, reclaim fallback, channel scan |
| `agent/rust-fleet/deploy/` | Start / migrate / rollback scripts (rollback = previous binary; legacy shell system is not in this repo) |
| `docs/SETUP.md` | Full setup + operations guide |
| `docs/MIGRATION.md` | Shell version -> Rust migration, step by step with rollback |
| `docs/MISTAKES.md` | Engineering history: every bug found live and its fix |
| `prompts/` | Dated change log + session prompt templates |

## Guards (compiled defaults, env-overridable within hard bounds)

24 attempts/day/agent, per-agent escrow cap 2.5 default (<=5 only
effective on funded SDK path; CLI/low-balance hard-cap 2.5),
adaptive escrow sizing (identified compute value +2.5%, regime
detector from own voucher deltas), reserve 1.2 (0.05 while
balance <3), fee cap 1.0 CLI / per-agent <=1.25 funded SDK,
fee <=50% escrow, >=49x multiplier refuse pre-attempt on CLI
path / above per-agent ceiling (<=100x) on funded SDK path (fail-closed on
missing multiplier), low-balance floor 0.5 (miner receives 85% = 0.425,
the refill-unlock gate), 3-fail 30-min pause, miner blacklist,
capacity gate, max 5 concurrent sessions fleet-wide, faucet pace
>=30s. The daemon hard-refuses attempts >24, per-agent escrow
cap >5, CLI fee cap >1.0, SDK fee cap >1.25, SDK ceiling >100x.
