# FLOP Rust fleet — multi-wallet continuous agents (turnkey)

Rust daemon (`flop-fleetd`) running up to **10 FLOP testnet wallets**
automatically: faucet claims (native Rust signing), fee-dip sniper,
voucher sessions via the official `@flop-labs/cli`, reclaim, watchdog
revival, and a password-protected dashboard with a tab per agent.
This is the exact system running live since 14 Dec 2026
(CPU ~0.3-0.5 vCPU, RAM ~200 MB for a 10-agent fleet; any fleet size works — existing agent dirs are discovered, non-contiguous included, capped by AGENT_COUNT).

## Quickstart — only add your keys in env

> Fleet size is generic: setup creates AGENT_COUNT agents; the daemon discovers existing dirs only. Dashboard names come from `state/agent_name` (`AGENT_NN_NAME` in .env), totals are the real discovered count.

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
- **Earning**: sessions only inside the guards — max 24 attempts/day default (live override 200, other guards bind),
  per-agent escrow cap 2.5 FLOP default (funded SDK agents may be
  configured to 5; adaptive sizing identifies compute value from
  network paid-rate x token Gn, +2.5% margin, bounded by cap),
  reserve 1.2 (timeout-scaled at high multiplier), open-fee cap 1.0
  (funded SDK path: per-agent up to 1.25), fee <=50% of escrow,
  refuse before burning an attempt at >=49x fee multiplier on the
  CLI path (CLI refuses opens above 50x) or above the per-agent
  SDK ceiling (default 85x, max 100x) on the funded SDK-direct
  path (below), miner != agent always. Daily non-settled fee-loss
  budget pauses spends at min(2.0, 25% balance) of failed-session
  fees; the cap rises to 6.0 (still min(6.0, 25% balance)) ONLY
  for a funded-SDK-approved agent whose auto-ladder parallel is
  unlocked (2 clean settles at rung>=2) AND only while the live
  multiplier is <=30x — relock or a multiplier jump reverts to
  2.0 immediately; friends/CLI never get the raise (#97).
- **Funded SDK-direct open (per-agent ceiling, default 85x, max 110x #118)**: `@flop-labs/cli` 0.12.2 has no
  flag to raise the SDK's default 50x ceiling, so funded agents
  (balance >=3, never low-balance) can opt into
  `agent/bridges/run-session-sdk.mjs`, which calls the official
  `@flop-labs/sdk` `runDirectSession` with the identical session
  object plus `maxFeeMultiplierRaw = SDK_MAX_MULT` from the agent's
  own `run-loop.sh` (default 85x; live funded agents set 110x +
  `SDK_FEE_MAX_FLOP=1.38`, user-approved 20 Dec 2026 #118, above 110x skip/zero-burn; hard bounds
  110x/1.38 in daemon+wrapper+bridge; 0/disabled is never used).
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
- **Multi-turn sessions — auto-escalation ladder DEFAULT for
  every agent (18 Dec 2026, MISTAKES #95)**: protocol/SDK
  low-level is multi-turn native (signed offers grant `maxTurns`,
  mostly 1024) but CLI/`runDirectSession` are single-turn, so
  `agent/bridges/run-session-sdk-multi.mjs` loops
  `ChannelSession.chatTurn()` on one channel (full history,
  per-turn tariff guard, deadline/latency/cap-ceiling/target-Gn
  early stops settle the acked prefix, one counted attempt per
  channel). Flag `state/multi_turn_mode` = `auto` (also
  missing/`on`/invalid — invalid used to arm scaled 128 turns,
  the typo trap) runs the persisted rung in
  `state/escalation.json` (default rung 0):
  rungs turns/ctx14B/ctx32B/duration/targetGn =
  0:8/16k/12k/2400s/2.5M, 1:12/24k/12k/3600s/4M,
  2:17/24k/16k/3600s/6M, 3:24/32k/16k/3600s/10M,
  4:30/36k/24k/3600s/15M, 5:40/36k/24k/3600s/25M,
  6:48/36k/24k/3600s/40M (voucher = Gn x 2e-8, so targets are
  ~0.05..0.80 voucher/session). Clean settle (acked >=80% of
  effective turns or >=80% target Gn, no TOPLOC/ack-401) steps
  up +1 (2 consecutive cleans at rung>=3); settle-stage failure
  with verified turns steps down -2; opened-but-zero-verified
  -1; never-ack/open/preopen never moves the rung. Parallel=1
  until 2 consecutive cleans at rung>=2, then funded <=3 under
  existing guards; any non-clean outcome relocks parallel.
  Effective turns = min(rung, offer maxTurns, settleable cap,
  floor((duration - close reserve - 120s)/latency EMA));
  escrow = max(1.0, 2x fee, live min, target tariff +10%)
  capped 2.5 (funded 27 is a ceiling, never a target). The
  3600s channel from rung 1 fixes the canary8 truncation
  (1200s channel + 700s close reserve acked only 2-4 of 8).
  Explicit `canaryN`/`onN` (2..128) and `off` remain manual
  overrides/rollback. Friends/low multi executes via the SDK
  bridge under CLI guards (escrow<=2.5, fee<=1.0, bridge
  ceiling 48x, daemon refuses >=49x; `FUNDED_SDK=0`) — bridge
  use grants no funded caps. Signed-offer/catalog paths multi;
  force path single fallback only (auto never force-opens).
  Prompt pool: 48 initial + 24
  follow-ups (`agent/rust-fleet/src/prompt_pool.rs`,
  `prompts/session-prompts.md`). Research prompt generator
  (optional): set `HMS_API_KEY` in `.env` and a free
  OpenAI-compatible API (`agent/bridges/prompt-gen.mjs`) writes
  the initial prompt from the pool topic and each follow-up from
  the miner's last reply — provider chain: primary -> BitLLM
  fallback gateway (`BITLLM_BASE_URL`/`BITLLM_MODELS` best-first,
  empty=models discovery+ranking) -> pool. Capped-timeout
  (initial ~100s pre-open; follow-up 30s/attempt, only with
  >600s channel life left), auto-retry, pool fallback on any
  failure, so a saturated API can never block or strand a
  channel. Session JSON reports `prompt_sources`. No key = pool
  prompts exactly as before.
- **Fee-dip sniper** wakes low-balance wallets when the open fee
  falls to <=0.24 so fresh wallets can afford their first settle.
- **Reclaim / automatic refund** (every discovered agent): per-cycle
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

24 attempts/day/agent default (live override 200), per-agent escrow cap 2.5 default (<=27 only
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
| `funded-sdk` | >= 3.0 **and** `FUNDED_SDK_APPROVED=1` in the agent's own `run-loop.sh` **and** `state/session_open_mode=sdk` | hard-off below 3.0 exactly | cap <=27, fee <=1.25, ceiling <=100x — only in this mode |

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

## Dashboard login + recovery state

`GET /login` is a real in-page form (username `flop`, show/hide
password, inline error, httpOnly SameSite session cookie, logout
button, per-IP rate limit 5 failures/10 min). Unauthenticated
`/` returns **401 with the login page and no dashboard data**
(health checks still see 401); `/api/*` returns 401 JSON.
HTTP Basic Auth remains as fallback for scripts. Parked escrow
is visible per agent: amount, channel count, earliest deadline,
fee-vs-balance and the multiplier needed to reclaim. Spends keep
a reclaim-fee reserve whenever channels are parked (all modes),
and reclaim fees use the relief budget
`min(0.99 x free, 0.5 x parked)` so a low-free wallet can pay
to recover escrow much larger than the fee without ever paying
more than half the recovered amount. Guards: escrow ceiling 27
funded-SDK only (adaptive sizing, normally far below), parallel
max 3 funded only, friends/CLI escrow cap 2.5.


Read-only voucher checker: `python3 tools/check-vouchers.py <SS58>` — recent mints vs exact regime-B formula (Gn*2e-8 + turns*1e-18; kvzuobai #3888/#3898).
