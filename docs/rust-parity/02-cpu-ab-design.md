# 02 — CPU A/B design (shell vs Rust)

Baseline given (earlier measurement, not re-measured here): shell loops
0.3–0.9% CPU each, host-wide load ~62–77, cgroup cap 1.3 vCPU, cumulative
usage/throttling huge. Load average is host-wide (other tenants) — it is a
confounder to record, never the outcome metric.

## Where CPU goes today (structure, from audit)
Per agent per cycle: bash + ~11–13 curl + dozens of python3 heredoc
invocations (every parse/guard/state read is a fresh interpreter; log()
alone forks python3 per line; offer merge parses 300 mailbox rows +
flopmesh in python). ×10 agents, largely duplicated identical polling
(mailbox/flopmesh/catalog/live-pick/fee are fleet-identical; only
balance/vouchers/MintFleet-lookup/faucet are per-agent). Faucet: node
claim script per ≥30s shot ×10 (keyring import + curl child). Sessions:
Node CLI wrapper up to 1800s — by far the largest per-event cost, plus
live_offer_check CLI (≤11 candidates/cycle worst case), CLI balance
fallback, reclaim/scan node hourly + per cycle when channels tracked.
Dashboard: python ThreadingHTTPServer + per-poll upstream fetches.

**Estimates (labelled, not measured):** Rust single-binary polling with
shared fleet fetch (one mailbox/flopmesh/catalog/live-pick fetch serving
10 agents, per-agent balance/voucher/faucet only) should remove most
fork/exec + duplicate-parse CPU — plausibly the majority of *loop* CPU.
It cannot remove: Node CLI session-run cost while CLI is retained,
claim-script node cost unless faucet signing is reimplemented in Rust
(it can be — see 03), chain/miner wait time, or host throttling from
neighbours. If Rust keeps per-agent polling at same cadence, savings are
only fork/parse overhead, much smaller. Report both variants separately:
(A) Rust parity cadence per-agent, (B) Rust shared polling. B changes
request counts — that is a feature, but must not be conflated with A.

## Metrics (collect identically for shell and Rust)
Primary:
- cgroup v2 cpu.stat deltas over window: usage_usec, user_usec,
  system_usec, nr_throttled, throttled_usec; cpu.max quota/period.
  (If cgroup v1: cpuacct.usage/user/sys + cpu.stat throttled_time.)
  Report CPU-seconds/window and throttled fraction. Cumulative counters
  are meaningless — always deltas between window start/end snapshots.
- Per-category process CPU/RSS: sample /proc (or pidstat) every 5s,
  classify by cmdline: bash-loop, faucet-loop, fee-sniper, dashboard,
  curl, python3, node-claim, node-reclaim/scan, node-CLI-session,
  node-CLI-offers/balance, tmux/watchdog, other. Sum utime+stime deltas
  per category (handle PID churn via cumulative sampling of short-lived
  curl/python — /proc sampling undercounts forks; complement with
  cgroup total as ground truth and category shares as approximate).
  RSS: sum per category (peak + mean), count processes.
Denominators (normalization — mandatory):
- main-loop cycles completed per agent, faucet shots by outcome class,
  HTTP requests by endpoint (count from logs/instrumentation; Rust must
  log request counts equivalently), CLI invocations by type, sessions
  attempted/opened/settled, reclaim/scan runs, dashboard polls.
- Derived: CPU-s per cycle, per 100 HTTP requests, per faucet shot,
  per session-attempt (excluding CLI-session category, reported apart),
  throttled_usec per usage_usec.
Context: host loadavg 1/5/15, steal time (/proc/stat), fee multiplier
regime (ceiling-refusal vs spending), sessions running, deploys/restarts.

## Protocol
Phase 0 — instrumentation parity: Rust emits same cycle/shot/attempt log
lines (or a metrics file) so denominators are countable both sides.
Shell side: count from existing logs (cycle start/done, faucet shot
lines, spend CONFIRMED/refused). Verify counters on a 1h shell window
before any A/B.

Phase 1 — staging simulation (primary evidence):
- Recorded fixtures replayed by local fake HTTP servers (mailbox 3×100,
  flopmesh, catalog, live-pick, flopscan, MintFleet, faucet matrix) +
  fake CLI (scripted offers/balance/session outcomes incl. 1800s→shortened
  session stub with fixed CPU burn, or session path disabled both sides).
- 10 agents, identical config/cadence (use live cadence once verified —
  120s vs 30s matters 4×), identical fixture timing/latency.
- Runs: shell, Rust-A (per-agent polling), Rust-B (shared polling).
  Each ≥2h after 10min warmup, ≥3 repeats, order rotated. Same machine
  class; ideally same box in quiet window, else staging VM with CPU cap
  pinned to 1.3 vCPU (cgroup quota) to reproduce throttling regime.
- Success: primary metric CPU-s/cycle and throttled fraction with
  repeat-to-repeat spread reported; claim improvement only if Rust <
  shell beyond spread in ≥3 repeats.

Phase 2 — live shadow (read-only): Rust polls live endpoints in shadow
state root, no claim/spend/reclaim, alongside shell. Measures real
endpoint latency/parse cost + decision parity. ≥24h. Note: shadow adds
load to live box — run on staging if box throttling is severe; if on
wowo, cap shadow to 1-agent-equivalent polling first, then 10.
Phase 3 — canary A/B live: one friend agent on Rust, rest shell,
≥24h incl. fee-regime change if possible; compare that agent's
category CPU + denominators vs its own shell baseline week and vs a
matched shell agent same window. Then fleet switch with before/after
cgroup windows matched by time-of-day and fee regime (≥48h each side
preferred; fee ceiling periods have zero sessions — never compare a
ceiling-refusal window against a spending window).

## Confounders & controls
- Host overload/neighbours: throttled fraction + steal recorded; discard
  or flag windows with extreme throttling; repeats + rotation in staging.
- Fee regime: sessions dominate when spending; stratify by mult <49 vs
  ≥49 and by sessions attempted; report session-category CPU separately.
- Friend-fix deploys/restarts: freeze code during windows; log restarts;
  warmup exclusion 10min after any restart (identity cache, catalog cache).
- Faucet outcome mix: 503/429/queued change shot counts; normalize per shot.
- Dashboard viewers: /api/live upstream fetches per 5s poll; fix viewer
  count (0 or scripted 1) during windows.
- Clock/UTC day boundary: attempt counters reset; align windows to UTC.
- Proxy vs direct faucet egress: record; proxy adds curl cost variance.

## Success criteria (pre-register before measuring)
- Parity first: decision/state equivalence (01 §7) — CPU win with parity
  loss is failure.
- Rust-A: ≥30% lower CPU-s/cycle (loop categories excl. CLI-session)
  vs shell in staging, beyond repeat spread. (Threshold is a proposal
  for operator approval, not a measured expectation.)
- Rust-B: additionally ≥70% fewer fleet-identical HTTP requests
  (mailbox/flopmesh/catalog/live-pick) with no decision staleness
  beyond shell's (shared fetch age ≤ cycle interval).
- No regression: throttled fraction not higher, RSS total lower,
  cycle latency (start→done) median not worse, faucet pace ≥30s kept.
- Report absolute CPU-s and denominators alongside percentages; no
  loadavg claims; label every estimate.
