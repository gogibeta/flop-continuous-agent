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
  proxies in `.env`). Fresh wallets receive the 1 FLOP starter grant,
  settle a first session via the low-balance path, and unlock
  refills (`max(10, 2x settled spend)`, cap 1000/day).
- **Earning**: sessions only inside the guards — max 24 attempts/day,
  per-agent escrow cap 2.5 FLOP default (funded SDK agents may be
  configured to 5; adaptive sizing identifies compute value from
  network paid-rate x token Gn, +2.5% margin, bounded by cap),
  reserve 1.2, open-fee cap 1.0, fee <=50% of
  escrow, refuse before burning an attempt at >=49x fee multiplier
  on the CLI path (CLI refuses opens above 50x) or >85x on the
  funded SDK-direct path (below), miner != agent always.
- **Funded SDK-direct open (85x)**: `@flop-labs/cli` 0.12.1 has no
  flag to raise the SDK's default 50x ceiling, so funded agents
  (balance >=3, never low-balance) can opt into
  `agent/bridges/run-session-sdk.mjs`, which calls the official
  `@flop-labs/sdk` `runDirectSession` with the identical session
  object plus `maxFeeMultiplierRaw = 85x` (hard max; 0/disabled is
  never used). Enable per agent: `echo sdk > <agent>/state/session_open_mode`
  (env `FLOP_SESSION_MODE=sdk` also works; flag wins). Rollback is
  instant: `echo cli > <agent>/state/session_open_mode`. All other
  guards unchanged (per-agent escrow cap, fee cap 1.0, fee <=50% escrow,
  reserve 1.2 — raised to cover a timeout reclaim at the current
  multiplier when that exceeds 1.2). Missing/stale multiplier data
  refuses fail-closed on every path; a proven pre-open ceiling
  refusal refunds the counted attempt.
- **Fee-dip sniper** wakes low-balance wallets when the open fee
  falls to <=0.24 so fresh wallets can afford their first settle.
- **Reclaim** auto-submits `computeChannel.timeout` for stuck
  channels inside a strict fee budget.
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
| `agent/bridges/` | Node bridges the daemon still calls: session open (official CLI wrapper + funded SDK-direct 85x bridge), faucet fallback, reclaim fallback, channel scan |
| `agent/rust-fleet/deploy/` | Start / migrate / rollback scripts (rollback = previous binary; legacy shell system is not in this repo) |
| `docs/SETUP.md` | Full setup + operations guide |
| `docs/MIGRATION.md` | Shell version -> Rust migration, step by step with rollback |
| `docs/MISTAKES.md` | Engineering history: every bug found live and its fix |

## Guards (compiled defaults, env-overridable within hard bounds)

24 attempts/day/agent, per-agent escrow cap 2.5 default (<=5 only
effective on funded SDK path; CLI/low-balance hard-cap 2.5),
adaptive escrow sizing (identified compute value +2.5%, regime
detector from own voucher deltas), reserve 1.2 (0.05 while
balance <3), fee cap 1.0, fee <=50% escrow, >=49x multiplier refuse
pre-attempt on CLI path / >85x on funded SDK path (fail-closed on
missing multiplier), low-balance floor 0.5 (miner receives 85% = 0.425,
the refill-unlock gate), 3-fail 30-min pause, miner blacklist,
capacity gate, max 5 concurrent sessions fleet-wide, faucet pace
>=30s. The daemon hard-refuses attempts >24, per-agent escrow
cap >5, fee cap >1.0.
