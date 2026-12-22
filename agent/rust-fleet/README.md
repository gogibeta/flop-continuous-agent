# flop-fleetd — Rust fleet daemon

Single-binary Rust port of the shell master fleet (`flop-loop.sh` +
`faucet-loop.sh` + `fee-sniper.sh` + `watchdog.sh` + dashboard), built
14 Dec 2026. **Scope: fleet daemon** (operator-authorised
14 Dec 13:56 IST, conditional on perfect Instabox retest — passed
16/16, simulate 50/50 refusals). Layout: tmux `flop-rust`
(`run --root /opt --confirm-spend`, CONFIRM_SPEND=yes), `flop-dash`
(dashboard 8080/127.0.0.1), `flop-dash-pub` (27117/0.0.0.0),
`flop-watchdog` (`watchdog --execute` with `FLOP_RUST_MODE=1`, revives
Rust sessions only — shell-mode watchdog would revive shell daemons
against Rust flocks, never run it against the Rust fleet), plus
tailscaled = 5 tmux. Binary + `start-rust.sh` / `migrate-to-rust.sh` /
`rollback-to-shell.sh` in `/opt/flop-rust/` on the box. Guards unchanged
(24/day default, live override 200 hard max, per-agent cap 2.5 default / 27 ceiling funded SDK, adaptive sizing, reserve 1.2/0.05, fee 1.0 CLI / <=1.38 funded SDK, ratio 50% + tariff exemption, 49x CLI / <=110x funded SDK ceiling, breaker 3/600s, parallel funded<=6 friends<=3 fleet<=16, CLI 0.13.0/SDK 0.18.0/runtime 1014058,
low 0.5/0.6 + #58). Settle proof pending: migration happened at fee
~92x, all cycles correctly refused with zero attempts burned; first
settled session under Rust still to be observed when fee <49x.

## Source snapshot (rebase record)

Master files read for this port, re-checked before finalizing
(14 Dec 2026 ~07:40 UTC). The friend-wallet fix landed during the task:
`flop-loop.sh` changed 07:24 → **07:35 UTC** (MISTAKES #58: hard 0.25
low-balance recheck cap removed; low-balance escrow is variable
`max(0.5, 2×fee)` via ratio_floor, prefer-0.6 only when ratio_floor < 0.6
and affordable). Rust was rebased onto that version
(`guards::low_balance_desired` + `guards::low_recheck_abort`, tested).

| File | mtime (UTC) | sha256 (first 16) |
|---|---|---|
| flop-loop.sh (2314 lines) | 2026-12-14 07:35:30 | 41d04f61b8064619 |
| faucet-loop.sh | 2026-12-14 07:24:18 | a5972e6ae39bb5bf |
| fee-sniper.sh | 2026-12-14 07:24:18 | 98e7734fabda235c |
| watchdog.sh | 2026-12-14 07:24:18 | 40eca9a2a14d0abc |
| reclaim-timeout.mjs | 2026-12-14 07:24:18 | aec5b19c3414e0f8 |
| claim-async-faucet.mjs | 2026-12-13 14:56:13 | e56dd63470af58c4 |
| dashboard.py | 2026-12-13 19:38:38 | ff3946613cfad50e |
| serve-dashboard-auth.py | 2026-12-11 22:07:00 | 19da709812b68ef0 |
| run-settled-session.sh | 2026-12-13 19:38:38 | 6d085a785385bc76 |

If any hash differs, re-diff behavior before trusting parity.

## Build

Rust was installed user-locally (no sudo):
`~/workspace/tools/rust/{rustup,cargo}`, cargo/rustc 1.100.1 stable minimal.

```bash
export RUSTUP_HOME=$HOME/workspace/tools/rust/rustup
export CARGO_HOME=$HOME/workspace/tools/rust/cargo
export PATH=$CARGO_HOME/bin:$PATH
cd ~/workspace/flop-testnet/rust-fleet
cargo test --release                                   # 83 unit + 5 integration
cargo build --release                                  # glibc dynamic, 1.0 MB
cargo build --release --target x86_64-unknown-linux-musl  # static-pie, 1.2 MB
```

Dependencies: `serde_json =1.0.145` only (pinned in `Cargo.lock`, 12
packages incl. transitive). No async stack: threads + shared snapshots.
SHA-256/base64 implemented in `src/util.rs` (vector-tested) for the
dashboard hash format. HTTPS/proxy transport is a `curl` subprocess
(same transport the master claim script uses; proxy credentials via env,
never argv/logs) — see gaps.

Binary: musl build is `static-pie linked`, `ldd` = "statically linked",
1.3 MB stripped. glibc build links only `libc.so.6` + `libgcc_s.so.1`.

## Run (staging first, always)

```bash
BIN=target/x86_64-unknown-linux-musl/release/flop-fleetd
$BIN self-test --staging --root /path/to/staging-root
$BIN simulate --cycles 3                 # AGENT_COUNT agents (default 10) vs fixtures, no network/spend
$BIN once --agent 4 --staging --root /path/to/staging-root --dry-run
$BIN dashboard --staging --root /path/to/staging-root --port 18080
$BIN fee-sniper --once --staging --root /path/to/staging-root
$BIN watchdog --once --staging --root /path/to/staging-root   # report-only
$BIN reclaim --agent 2 --dry-run --staging --root /path/to/staging-root
$BIN reclaim --hourly --dry-run --staging --root /path/to/staging-root
$BIN run --staging --root /path/to/staging-root --no-spend --cycles 1
```

Safety gates: `--staging` refuses root `/opt`; staging/dry-run/no-spend
each independently forbid spend and claim execution. Live spend requires
**all** of: non-staging root + `--confirm-spend` + env `CONFIRM_SPEND=yes`
+ no `--dry-run`/`--no-spend`. Tests never spend or claim.

Config discovery matches the live layout: root contains `flop-agent`
(agent-01) and `flop-agent-02..10`; per-agent `run-loop.sh` exports are
parsed (never executed), process env wins; identity from `keys/.identity`,
keystore `keys/agent-*.json`, password file `keys/.password` (read only to
pass to the Node bridge via env, never logged). State files keep master
names/formats (`state/balance`, `spend_count_today`, `miner_outcomes.json`,
`cooled_miners.json`, `faucet_claim.json`, `known_channels.json`,
`dashboard/status.json`, fleet registry, fee-state, proxy cooldowns), so
shell and Rust can read each other's state during A/B.

## Architecture

- `src/guards.rs` — pure guard math: 24 attempts/day default (live 200, hard max 200), per-agent escrow cap, adaptive sizing,
  reserve 1.2 timeout-scaled (effective 0.05 while balance <3), fee gate 1.0 CLI / per-agent ≤1.38 funded SDK, fee ≤50%
  escrow (+ tariff exemption), ≥49x CLI / ≤110x funded SDK ceiling refuse pre-attempt, funded target
  `min(cap, balance−fee−reserve)`, low floor 0.5/prefer 0.6/#58 variable
  escrow, breaker 3 fails/600s + probe, fee-loss min(40/day, 80%), blacklist ≥3 fails/0 settled/<24h,
  capacity ≥6000 G_n/s fail-open, probe validation, prompt pool.
- `src/fee.rs` — live fee (live-pick → MintFleet multiplier, 0.0118×mult
  ×1.02, stale fails closed), fresh recheck ≤60s, multiplier ≤90s,
  sniper evaluation (2 sources agree ≤20%, stale 90s, mult>45 fail-closed,
  dip ≤0.24, episode hysteresis 0.29, reclaim threshold clamp).
- `src/candidates.rs` — mailbox/flopmesh/catalog-miner merge + endpoint
  discovery (catalog first, flopmesh overrides), master funded/low
  sorts + top-30 truncation, gates, live-offer best pick, catalog 14B
  pick+fallbacks parser, live-pick force parser/busy thresholds,
  mailbox-presence + modelHash resolution.
- `src/faucet.rs` — pure claim state machine: `parseOutcome` port,
  nonce/egress decisions (queue-busy same nonce+egress, daily-cap keep,
  terminal fresh, receipt poll, sticky egress wait, only `ip_*` 429
  rotates/cools, agent-cap 429 same egress, spend-missing ≥300s,
  grant balance-delta verify, pace ≥30s, random non-cooled proxy).
- `src/registry.rs` — anti-herding registry, master JSON shape, max 5
  concurrent/distinct miner, TTL 1900s, corrupt quarantine, fail-closed.
- `src/http.rs` — curl transport + fixture transport + shared
  single-flight TTL cache (one fee + one mailbox snapshot fleet-wide).
- `src/engine.rs` — per-agent cycle in master order (identity CLI
  check 6h-cached, mintfleet/balance/vouchers with flopscan-authoritative
  + CLI zero-confirm, offer scan snapshots + last-good state files,
  spend plan catalog-14b -> live-pick-force -> signed-offer with master
  gated budgets/cooldowns/recheck-abort fallthrough, per-cycle reclaim,
  status + dashboard.py generation), faucet driver, hourly
  scan+reclaim; session/claim/reclaim/scan execute through Node bridges
  (`run-settled-session.sh`, `claim-async-faucet.mjs`,
  `reclaim-timeout.mjs`, `find-channel-by-tx.mjs`) with
  timeouts/env/output capture.
- `src/dashboard.rs` — std-TCP Basic Auth server, existing
  `salt$sha256(salt+password)` format, `/` (11 tabs: Fleet + Agent
  01–10; serves generated `dashboard/index.html` when present),
  `/api/live`, `/api/fleet`, `/api/logs` payload-compatible.
- `src/ops.rs` — watchdog decisions (faucet heartbeat >600s, sniper
  >300s, revive missing; staging report-only, never restarts live tmux),
  hourly scan+reclaim schedule (immediate, then 3600s; wired into both
  `run` and `watchdog`), and fee-sniper poll/trigger discipline
  (spacing 240s, TTL 600s, cooldown 1800s, one outstanding, order
  04/08/07/10 then reclaim 02/03/05/09).
- `src/util.rs` locks are real flock(2) (same paths/mechanism as the
  shell master, so shell<->Rust writers interlock during migration;
  O_CLOEXEC means bridge children never inherit a daemon lock). `run`
  holds fleet + sniper + per-agent `state/loop.lock` +
  `state/faucet-loop.lock` for its lifetime and exits if any is held —
  a still-running shell daemon blocks Rust instead of double-spending.

## Measured (local VM, 14 Dec 2026)

- Tests: **49 unit + 5 integration, all pass** (`cargo test --release`,
  parity-gap closure 14 Dec 2026). Integration covers dashboard.py
  bridge generation, catalog/cheapest state files, hourly dry-run, and
  `run` refusing when an external flock holder owns the daemon lock.
- Simulation (10 agents × 1 cycle, 300-offer mailbox fixture, shared
  cache, real dashboard.py copied into staging agent-01): wall ~200 ms,
  **~20 ms per agent-cycle**, CPU 160 ms, RSS 3.9 → 10.2 MB,
  **38 HTTP calls** for 10 agent-cycles (mailbox/flopmesh/catalog/
  live-pick shared fleet-wide; mintfleet+flopscan balance/vouchers are
  per-address). Generated index.html served behind Basic Auth
  (no-auth 401, auth 200). All decisions refused under no-spend.
- `cpu-bench`: 2M guard evaluations in 18 ms (~109M/s), RSS 2.5 MB.
- Dashboard staging live test: no-auth 401, wrong password 401,
  correct 200 with 11 tabs, `/api/fleet` + `/api/live` + `/api/logs` 200.

## Parity matrix

Status: **R** = implemented in Rust, **B** = bridged to existing Node/shell,
**M** = missing/partial (gap).

| Shell feature | Status | Notes |
|---|---|---|
| Guards (24/day default live 200, cap 2.5 default / 27 funded SDK, adaptive sizing, reserve, fee 1.0/1.38, ratio, 49x/110x ceilings, breaker 3/600s) | R | exact values, unit-tested |
| Funded partial-affordability target (#56) | R | min(cap, bal−fee−reserve) |
| Low-balance floor/prefer + #58 variable escrow, no 0.25 cap | R | rebased 07:35 UTC master |
| Attempt counting pre-wrapper, UTC rollover | R | same state files |
| Proven-outcome classification, preopen classes | R | settle proof window, voucher/refill delta |
| Breaker 3 fails/600s + probe, blacklist, cooldowns | R | |
| Live fee + fresh recheck + multiplier | R | shared cache instead of per-agent files |
| Mailbox 300 offers, merge/sort/gates | R | flopmesh offers+miners + catalog miners endpoint discovery, onChainFacts, master sorts/top-30, cheapest.json shape |
| Catalog 14B pick path | R/B | pick+fallbacks fetch/parse, ≤5 choices/≤3 gated, mailbox-presence, gate/probe/hash/live-offer, via offer bridge |
| Live-pick force path | R/B | fresh ≤180s, busy in_progress≥5/waiting≥10, gate/probe/registry, via force + pick RPC, duration 1200 |
| Flopmesh-force fallback | M | disabled in master too (proven dead); not ported |
| Miner gate (flopscan, capacity 6000) | R | fail-open on API down |
| Probe /session/info-proof | R | 32-byte hex challenge, genesis/model checks |
| Live mailbox offer gate | B | CLI `session offers` subprocess |
| Anti-herding registry max 5 | R | real flock(2), interlocks with shell writers |
| Session open/settle | B | `run-settled-session.sh` + CLI; 1800s/1536 hard guards passed |
| Channel-id recovery (wrapper fallbacks) | B | wrapper does it; Rust extractor ported+tested, unused |
| Faucet state machine decisions | R | pure transitions, full test coverage |
| Faucet signing + POST + receipt poll | B | `claim-async-faucet.mjs` (Polkadot keyring ed25519) |
| Proxy claim-only, sticky egress, ip_* rotation | R | selection/cooldowns; transport via curl env proxy |
| Grant delta verify, spend-missing backoff | R | |
| Fee-sniper poll/state/triggers | R | test-threshold override not ported |
| Watchdog revive/heartbeat/hourly reclaim | R/B | hourly scan+reclaim wired into `run` + `watchdog` (immediate then 3600s, own flock, sequential per agent) |
| Reclaim decisions/safeguards | R | pure decision fn tested |
| Reclaim submission + channel scan | B | `reclaim-timeout.mjs --live` + hourly `find-channel-by-tx.mjs --scan '' 30`, even with empty known list |
| Dashboard auth + /api/live + /api/fleet + /api/logs | R | payload-compatible; staging /api/live is state-file only |
| Dashboard HTML generation (dashboard.py) | B | bridged every cycle (status/index/log args); server serves generated index, else Rust 11-tab index |
| Balance/voucher reads | R/B | master order: flopscan authoritative, CLI unknown/zero-confirm, MintFleet fallback; voucher streams + detail file |
| Identity verification (CLI keys inspect, 6h cache) | R/B | keystore presence every cycle, version+inspect cached 6h on match only, spending-wallet check; bounded timeouts added |
| Faucet method (a) 2-step / CLI shot in main loop | M | dedicated faucet driver only (single-owner rule kept) |
| JSONL logs | R | same shape + agent field |
| Daemon stagger, fee-dip wake, single-instance | R | stagger %120 + interval jitter + wake; lifetime flock fleet/sniper/per-agent loop+faucet locks |
| Native ed25519 keystore decrypt/sign | M | phase 2; do not invent crypto — bridge until then |
| Native Substrate session/reclaim signing | M | phase 2; CLI/wrapper bridge |

**Earning-path parity closed in staging (14 Dec 2026), not yet proven
live.** Catalog, live-pick force and offer paths now run in master
order with master gated budgets, cooldowns (gate 120/10m, probe 45m,
live-offer/hash 10m), registry, fresh-fee recheck fallthrough and
attempt accounting; hourly scan+reclaim, daemon flock, identity CLI
check and dashboard.py generation are wired. Offer-only was NOT
earning-equivalent (live-pick force has a proven settle, MISTAKES #52),
which is why the force path was ported rather than argued away.
Remaining gaps are execution bridges (native ed25519/Substrate signing
is phase 2), the disabled flopmesh-force experiment (disabled in
master too), faucet method (a) in the main loop (single-owner rule),
and the informational MintFleet miner note. Migration still requires
shadow/canary proof + explicit user approval; do not run Rust `run`
and the shell watchdog revive loop against the same fleet (watchdog
would revive shell daemons that then exit on the flock Rust holds).

## Rollback

One command on the box: `bash /opt/flop-rust/rollback-to-shell.sh`
(stops Rust watchdog first, then daemon/dashboards, waits for flock
release, restarts the full shell tmux fleet + shell watchdog; state
files are format-compatible). Tested live 14 Dec 2026: rollback
restored 25 tmux + dashboard 401, then re-migrated to Rust cleanly.
Re-migrate: `bash /opt/flop-rust/migrate-to-rust.sh` (aborts if a
session wrapper is running). Never run shell loop and Rust `run`
against the same agent dir at once (single spender / single faucet
owner invariants); the daemon flock (22 locks) enforces this.

## CPU optimization pass (14 Dec 2026, live)

Profile verdict: the Rust daemon itself is negligible (~0.4% CPU,
13-24MB); CPU is Node bridge spawns (faucet claim / reclaim / scan,
~180-350MB RSS each under proot), synchronized 10-agent cycle bursts,
and telemetry fsync/write churn. Behaviour-preserving fixes deployed
(guards, attempt counting, faucet nonce/egress semantics unchanged):

- Faucet thread honours computed backoff (was fixed 30s sleep) and
  `decide` Wait caps raised 60s -> 300s: spend-missing locked agents
  shoot the Node claim bridge at most every ~5 min instead of ~90s;
  long sleeps wake early if refill flips unlocked (settle landed).
- Live spend-impossible precheck skips the offer scan (shared fetches
  + 10x merge/sort/snapshot writes) when spend_plan would refuse
  identically (pause/attempts/no balance/no fresh fee/ceiling/
  unaffordable). Staging/dry-run always scan; fee-dip wakes scan fresh.
- dashboard.py generated for agent-01 only (only served dir); daily
  status markdown still written for all agents.
- Per-agent cycle threads (was concurrent-then-join): de-synchronised
  bursts, one session no longer stalls the fleet, fee-dip trigger
  wakes only its agent. Same per-agent cadence.
- Bridge concurrency cap 3 (short Node bridges) + curl cap 8;
  permit held before faucet decide so nonce decisions never queue stale.
- Hourly scan+reclaim gated at fee mult >45x to once per 6h (reclaim
  unaffordable there; 20 Node spawns/hour saved); hourly at <=45x.
- Per-cycle reclaim throttled to 10 min/agent (immediate at <=5.5x).
- Telemetry writes: write-if-changed + no fsync (status, snapshots,
  fee state); fsync kept for nonce/attempt/claim state. Unique tmp
  names per writer (pid-only suffix could collide across threads).
- Dashboard /api/live cached 20s, /api/fleet 5s, /api/logs tail-seek
  (was 2 curl spawns + 4 whole-file reads per hit).
- Child stdout/stderr drained concurrently (pipe-buffer deadlock
  could stall a bridge to timeout); flopscan miner gate cached 30s;
  watchdog one `tmux list-sessions` per scan.

Remaining big lever: native Rust signing (ed25519 keystore decrypt +
Substrate extrinsic + faucet POST) would delete the Node claim/reclaim
bridges entirely — phased project, needs throwaway-keystore proof
before touching the money path. Native pooled HTTP (ureq/rustls)
replacing curl spawns is second.

## Phase 2 — native faucet signing (14 Dec 2026, user-approved)

Native Rust keystore unlock + ed25519 sign + faucet POST/receipt poll
(`src/keystore.rs`, `src/faucet_native.rs`), byte-compatible with
claim-async-faucet.mjs (@polkadot/keyring 14.0.3, verified live in
wowo claim-deps; Phase 1 throwaway parity in
`../rust-native-signing-phase1/`). Crates pinned: ed25519-dalek
=2.2.0, scrypt =0.11.0, xsalsa20poly1305 =0.9.1, blake2 =0.10.6,
bs58 =0.5.1 (musl static OK).

Design choices:
- **Per-claim unlock, globally serialized** (not keys held for daemon
  lifetime): scrypt N=2^17 is ~1.2s + ~128MiB transient; the global
  lock bounds transient RAM to one unlock fleet-wide and keeps each
  secret resident for seconds, not forever. Still far cheaper than a
  Node bridge spawn (~300MB + its own unlock). Poll shots never unlock.
- Password file JS-trim semantics replicated exactly; seed/dk/
  plaintext/password buffers scrubbed; SigningKey zeroizes on drop.
  Secrets never logged; signature travels in curl stdin body, receipt
  in a curl `--config` stdin header (bridge puts both in argv).
- Derived SS58-42 address must match `.identity` or the native path
  refuses and falls back to the Node bridge for that shot (loud
  `FAUCET_NATIVE_FALLBACK` log); any pre-POST keystore/password
  failure falls back the same way. After the POST is sent there is
  never a fallback (claim may be accepted; nonce/receipt preserved).
- State machine identical to the bridge: claim lock file shared with
  Node (O_EXCL, 180s stale), `submitted_unknown` row (mode 600)
  persisted before unlock/POST, queue-busy/daily/agent caps/429 keep
  nonce+egress, terminal mints fresh, only `ip_*` 429 rotates egress,
  spend-missing >=300s backoff, pace floor 30s, grant verified by
  balance delta in the engine (unchanged).

Feature flag per agent: `state/faucet_native_mode` file containing
`node` | `shadow` | `native` (read every shot; rollout/rollback are
flag flips, no restart), env `FLOP_FAUCET_MODE` as fleet default,
absent/invalid = `node`. Shadow: native unlock+sign computed, Node
still sends, sha256(sig)+sha256(msg) compared (bridge emits hashes
only when `FLOP_EMIT_SIG_HASH=1`; signature itself never logged).
A shadow mismatch logs `FAUCET_SHADOW_MISMATCH` and disables shadow
for that agent in-memory (Node keeps sending) until restart.

Rollout order (each step: 5 tmux, dashboard 401 local+public,
attempts/balances/vouchers unchanged): deploy binary default-node ->
shadow all agents (>=20 shots, all agents compared) -> canary one
locked friend native >=1h -> remaining friends -> funded 01/06 last.
Any proof failure: flag back to `node`, keep previous binary
(`/opt/flop-rust/flop-fleetd.prev-*`), shell rollback unchanged
(`bash /opt/flop-rust/rollback-to-shell.sh`). Node bridges remaining
after faucet native: session open (CLI), reclaim submit/scan
(Substrate extrinsic — separate phase), live-offer check,
dashboard.py generation.

Rollout result (14 Dec 2026, MISTAKES #63): shadow 108/108 hash
matches all agents, canary agent-04 native 66min/83 shots 0 fallback,
friends native 30min/294 shots, funded 01/06 last, fleet all-native
349 shots/30min 0 node shots 0 fallback, CPU window 0.30 vCPU
fleet-native vs 0.60 canary (1 native) / 0.70 shadow double-unlock.
Binary sha256 21bae69a...; prev node binary kept on box. Unproven
until fee falls: native grant finalize on a real grant, proxy-egress
native shot (all direct so far).

## Phase 3 — native reclaim signing (14 Dec 2026, user-approved)

Native Rust computeChannel reclaim (`src/reclaim_native.rs`):
hand-rolled SCALE extrinsic V4 for timeout(5)/expire_force_open(11)/
finalize(4) on pallet 103, mortal era 512 anchored at finalized
head, tip 0, nonce = system_accountNextIndex, CheckMetadataHash
Disabled — byte-parity vs @polkadot/api proven in the Phase 3
prototype (`../rust-native-reclaim-phase3/`, 5 vectors). Spec/tx/
genesis pinned (1014049/2/genesis 0x918abd58…cfd800): a runtime
upgrade fails closed to the Node bridge (`RECLAIM_NATIVE_FALLBACK`)
until re-validated. Zero new crates.

Channel storage decode (metadata type 826) is strict (exact length
incl. tail options, unknown variant refuses -> Node fallback) and
parity-tested against Node `channels(id).toJSON()` raw vectors for
the 4 live escrow-locked friend channels (agent/openedAt/sla/escrow/
state all match). Storage keys (twox128 + Blake2_128Concat) match
`api.query.*.key()` live values.

Guards ported 1:1 from reclaim-timeout.mjs: known-channel only,
agent == ours, state branch (Open past opened_at+max_duration ->
timeout; PendingAck past ack_deadline -> expire_force_open; Settling
past challenge_end -> finalize; Closed -> drop), fee quoted on the
exact signed bytes via payment_queryInfo, cumulative budget
(below-3 min(1.0, 0.85*free); funded timeout-scaled reserve cap
min(0.85*free, max(1.2, 0.015016*mult)), 16 Dec #69) incl.
dispatch-error fees, balance unknown
refuses, max 3/run, dedup vs reclaimed_channels, merge-on-write.
submitted_unknown (+tx hash, nonce, era expiry, pre-state) recorded
BEFORE author_submitExtrinsic; unknown outcomes never blind-retried,
resolve by channel state / account nonce / finalized head vs era
expiry (+64 margin); one stale-nonce refetch+rebuild. wallet_tx flock
serializes reclaim against CLI session opens (same account nonce);
session path waits <=180s then proceeds (never blocks earning).
Keystore unlock reuses Phase 2 (global serializer, address-mismatch
refuse+fallback); signature/extrinsic never logged (hash/call/fee
only), signed bytes travel in curl stdin body.

Flag per agent: `state/reclaim_native_mode` = node|shadow|native
(env FLOP_RECLAIM_MODE default, absent/invalid = node). Shadow:
native construct+sign+price every cycle (cheap; Node spawn stays
10-min throttled at unaffordable fees), Node still submits/refuses,
constructions logged to logs/reclaim-shadow-YYYY-MM-DD.log, no state
mutated. Native: Rust submits, inclusion poll 60s, pre-submit error
with nothing submitted falls back to Node.

Rollout result (14 Dec 2026, MISTAKES #64): deployed default-node
(binary a7514a59..., prev 21bae69a kept as flop-fleetd.prev-phase3-node;
5 tmux, dashboard 401 local+public, attempts/balances/vouchers
unchanged, faucet native 0 fallback), then shadow fleet-wide:
20/20 constructions (5 each agents 02/03/05/09, the escrow-locked
friends; other agents have no known channels), 0 fallback/mismatch,
fee 1.326-1.352 FLOP at 98.1-100x multiplier, budget_ok=false 20/20
correctly refusing vs free ~0.074-0.093, Node bridge in-shadow runs
submitted=0 agreeing, unlock median 413ms, CPU window 0.31 vCPU,
memory.current ~201MB. LIVE SUBMIT PENDING fee dip: multiplier
~99-100x vs canary thresholds 02<=4.87x, 03<=5.29x, 05<=4.20x,
09<=4.96x (clamp(0.85*bal/0.015016,3.5,5.5)); shadow stays on,
Node still submits if a dip comes first.
Node bridges remaining: session open (CLI), reclaim fallback + hourly
channel scan (find-channel-by-tx), live-offer check, dashboard.py.
Rollback: write node to state/reclaim_native_mode (instant, per
agent), prev binary /opt/flop-rust/flop-fleetd.prev-phase3-node,
shell rollback unchanged.

## Funded SDK-direct session open, 85x (15 Dec 2026)

`@flop-labs/cli` 0.13.0 (SDK 0.18.0, runtime 1014058) calls SDK `runDirectSession` without
`maxFeeMultiplierRaw`, so the SDK default 50x ceiling refuses opens
above 50x with no CLI override. Funded agents (balance >=3, never
low-balance/below-2) can instead use `run-session-sdk.mjs`, which
builds the identical session object the CLI builds (miner, model,
prompt, maxFlop, maxTokens 1536, maxDurationSeconds, via
offer/force, endpoint, mailbox indexer, genesis-pinned
`FlopClient.createWithKeypair` from the same keystore/password-env)
plus `maxFeeMultiplierRaw = 85x` (user max; hard-capped in daemon
validate + bridge; `0n` disable never used). Same wrapper
(`run-settled-session.sh`, `SESSION_OPEN_MODE=sdk`), same
session.json/last_session.json/known_channels recording, same
Preopen classification.

- Enable/rollback per agent, instant flag flip (read every cycle):
  `echo sdk > <agent>/state/session_open_mode` /
  `echo cli > <agent>/state/session_open_mode`
  (env `FLOP_SESSION_MODE` fallback, flag wins, default cli).
  Live: agent-01 + agent-06 = sdk; friends untouched (cli).
- Ceiling gates: CLI path refuse >=49x; SDK path refuse >85x;
  missing/stale multiplier refuses FAIL-CLOSED on every path
  (previously fail-open, burning counted attempts on CLI ceiling
  refusals). Bridge also re-reads chain
  `transactionPayment.nextFeeMultiplier` fail-closed immediately
  before open (SDK guard alone passes on undefined); exit 75 =
  proven pre-open, no tx.
- Attempt races fixed: funded recheck missing fee/mult now aborts
  before counting (was proceed); low-balance branch got the ceiling
  recheck it lacked; proven pre-open fee-ceiling refusal (no
  channel) refunds the counted attempt. 24/day still binds real
  attempts; count-before-wrapper preserved for crash safety.
- Timeout-reserve (kvzuobai): funded reserve =
  `max(1.2, 0.015016 * mult)` so post-escrow+fee free balance can
  always pay a timeout reclaim at the current multiplier; identical
  to plain 1.2 at <=79.9x, ~1.276 at 85x. Below-2 untouched.
- Fee gate unchanged: fee_max 1.0, ratio 50%, per-agent escrow cap (escrow
  5 NOT adopted). At 83-85x the planning estimate
  (0.0118*mult*1.02) exceeds 1.0, so opens require a fresh live fee
  quote <=1.0; no coefficient fudging.
- Below-2: no SDK/high-mult; reclaim wake threshold lower clamp
  (3.5x floor) removed — it woke agents whose timeout fee already
  exceeded their reclaim budget.
- Tests: 83 unit + 5 integration pass; bridge `--dry-run` prints
  constructed options (maxFeeMultiplierRaw=85000000000000000000)
  and refuses escrow>cap (5 funded SDK / 2.5 cli) / fee>1.0 / mult>85 / ratio violations.

## Funded cap raise 100x/1.25 + automatic refund fix (16 Dec 2026)

User-approved: funded SDK path ONLY (agent-01/06 live) ceiling
85x -> 100x and fee gate 1.0 -> 1.25, per-agent via run-loop.sh
`SDK_MAX_MULT=100` / `SDK_FEE_MAX_FLOP=1.25` (defaults stay
conservative 85/1.0; hard bounds 100/1.25 in daemon validate,
wrapper mode-aware validation, bridge HARD_MAX_MULT=100).
Effective only balance>=3 + not low-balance + sdk mode; CLI,
friends and low-balance keep escrow<=2.5, fee<=1.0, >=49x
refusal (proven by cap-matrix tests + self-test readback).
Planning-fee snapshot and fresh-fee recheck are path-aware:
funded SDK filters fee sources at 1.25 (live 1.18 / planning
1.2036 at 100x passes), every other path at 1.0. Reserve at
100x = 1.5016 (existing timeout-scaled formula).

Automatic refund (every discovered agent): reclaim budget cap fixed — funded
`min(0.85*free, max(1.2, 0.015016*mult))` in BOTH native Rust
and Node bridge (old flat 1.0 blocked agent-06's stranded
channel at 100x, quoted timeout fee 1.35); below-3/below-1
unchanged `min(1.0, 0.85*free)`. Below-1 dip queue: persistent
known_channels + `state/reclaim_queue.json` (class/threshold/
budget/mode, dashboard-visible), sniper reclaim wake extended
to all below-1 agents, auto-submit when quoted fee <=
0.85*balance at/below `min(5.5, 0.85*bal/0.015016)`x. Hourly
stranded scan no longer 6h-gated above 45x. Own fee only, no
subsidy. Native reclaim live submit stays `shadow` (Node bridge
submits, proven) until a locked below-1 friend canaries at a
dip — funded-last canary order preserved.

Dashboard: in-page `/login` form (httpOnly SameSite cookie, logout, per-IP rate limit), Basic Auth fallback; unauthenticated `/` = 401 login page with no data, `/api/*` = 401 JSON. Names from `state/agent_name`, real discovered total, parked-escrow recovery warnings. Reclaim-fee reserve applies in all modes while channels are parked; reclaim relief budget `min(0.99xfree, 0.5xparked)`.
