# FLOP Rust migration — Task C: parity / CPU A/B / subxt feasibility

Snapshot audited: master files as of **2026-12-14 07:24 UTC** (flop-loop.sh,
faucet-loop.sh, fee-sniper.sh, watchdog.sh, reclaim-timeout.mjs all
07:24:18–07:24:33 UTC — the friend-wallet fix deployment immediately before
this task). Audit run 2026-12-14 ~07:29 UTC. Re-check mtimes before relying
on this; if any master changed after 07:24 UTC, re-audit the delta.
Local CLI copy is @flop-labs/cli 0.11.1 / sdk 0.16.0, but the loop expects
CLI **0.12.1** live on wowo — local SDK surface is indicative, not exact.

Reports:
1. [01-parity-audit.md](01-parity-audit.md) — every integration, side effect,
   guard, state file, process; parity checklist + acceptance tests + switch gates.
2. [02-cpu-ab-design.md](02-cpu-ab-design.md) — apples-to-apples CPU A/B protocol.
3. [03-subxt-feasibility.md](03-subxt-feasibility.md) — replacing Node CLI with
   subxt/raw Substrate: verdict + phased proof plan.

## Executive summary

**Parity traps (highest risk first)**
1. **Per-agent identity/path isolation** (#50/#51): every hardcoded agent-01
   path/address/keystore/password/claim-file default silently cross-wires
   friends. Rust must resolve identity from the agent's own dir/keystore and
   fail closed on mismatch; acceptance test must run 10 fake agents and prove
   zero cross-writes. Never sed-substitute identity into a shared binary/config.
2. **Single-owner faucet + nonce/egress stickiness** (#53): nonce persisted
   BEFORE POST, queued receipt never overwritten, queue-busy/daily-cap/429 keep
   same nonce **and same egress**, only ip_* 429s rotate proxy, grant needs
   balance-delta proof (phantom-grant hole), no 24h park (300s pause).
3. **Attempt accounting**: 24/day counts attempts incremented *before* the
   wrapper; pre-attempt aborts (≥49x ceiling, fresh-fee recheck) count nothing
   and cool nobody; pre-open error classes (fee_ceiling/discovery_503/
   no_live_offer/nonce_used, no channel) don't blame the miner; settlement is
   proven by voucher/refill delta or settle_tx/cooperative in-window, never
   exit code (exit 124 can settle; exit 0 can be unknown).
4. **Unknown ≠ zero** everywhere: balance/voucher/fee reads fail closed for
   spend, keep last-good for display; flopscan zero must be CLI-confirmed.
5. **Mailbox is binding, snapshots are hints**: spend only after live
   `session offers` lookup (miner+modelHash, cap, duration≥600) + flopscan
   miner gate + `/session/info-proof` probe + fleet registry claim. Catalog/
   flopmesh/live-pick prices may be stale; join mailbox by miner (never
   enclaveKey); low-balance sort must happen before top-30 truncation.
6. **Anti-herding** (#52): registry max 5 concurrent, one agent/miner, TTL
   1900s, fail-**closed** on lock/corruption (current code; #52 text said
   fail-open — code wins), live-pick busy in_progress≥5 or waiting≥10.
7. **known_channels merge-on-write + flock** (#43/#51): wrapper, scan, reclaim
   all read-modify-write it; channel id only from near-"channel" 64-hex or
   ChannelOpened/ForceOpenRequested event, never any 64-hex (tx hashes).
8. **Guard values live in ≥5 places** (#56): loop defaults, wrapper hard
   validation, per-agent run-loop.sh env, fee-sniper hardcoded 24, dashboard
   label. Rust must have ONE config source + startup guard dump, or the same
   split-brain returns. Note build-agents-02-10.sh generates
   LOOP_INTERVAL_SECS=30 for friends vs 120 for agent-01 — verify live
   run-loop.sh on wowo before assuming cadence (not verified in this audit).

**CPU A/B**: measure cgroup cpu.stat deltas (usage/user/system/throttled/
nr_throttled) + per-category process CPU/RSS + normalized denominators
(cycles, HTTP requests, CLI invocations, sessions opened/settled, faucet
shots). Staging simulation first (recorded fixtures, 10 agents, shared vs
per-agent polling), then live shadow (read-only, no spend/claim), then
one-agent canary. Host load 62–77 is host-wide noise — never use loadavg as
the metric. Expectation (labelled estimate): Rust removes bash/curl/python
fork churn and 10× duplicated polling if polling is shared; it does **not**
remove Node CLI session cost (1800s wrapper, the dominant per-session cost)
or host throttling. See 02 for durations/confounders/success criteria.

**subxt verdict**: **Feasible and recommended in phases, but session-run is
the last thing to replace, not the first.** Balance/fee-multiplier/channel
reads and reclaim extrinsics (timeout/expireForceOpen/finalize, one H256 arg)
are straightforward dynamic-subxt work. Faucet signing is plain ed25519 over a
known message — easy once keystore decrypt (Polkadot JSON: scrypt +
xsalsa20-poly1305 pkcs8) is proven. Session open + turn protocol is a large
custom protocol (signed offer acceptance, enclave/agent sr25519 keys, receipt
verification, per-turn acks/checkpoints, DA transcript, TOPLOC evidence,
cooperative vs force settle) — reimplementing it in Rust is a multi-week
correctness project with escrow-loss failure modes; keep the Node CLI for
`session run` until a Rust implementation passes tiny-escrow live proofs.
