# 01 — Parity / integration audit (shell master @ 2026-12-14 07:24 UTC)

Sources read: continuous-agent/{flop-loop.sh (2310 lines), faucet-loop.sh,
fee-sniper.sh, watchdog.sh, dashboard.py, serve-dashboard-auth.py,
claim-async-faucet.mjs, reclaim-timeout.mjs, find-channel-by-tx.mjs,
mintfleet-lookup.sh, low-balance-spend.sh, run-loop-wowo.sh,
config.env.example}, run-settled-session.sh, deploy-to-agents.sh,
build-agents-02-10.sh, github-repo/docs/MISTAKES.md #50–56, README.
Live wowo state was NOT inspected (task forbids touching live fleet);
items marked **[verify-live]** must be confirmed on the box before switch.

## 1. Process topology (25 tmux sessions)

| Session | Count | Command | Restart rule |
|---|---|---|---|
| flop-watchdog | 1 | watchdog.sh (60s loop) | external 2h check / console revival (sandbox restart kills tmux) |
| flop-fee-sniper | 1 | fee-sniper.sh (python3 heredoc) | watchdog: missing → revive; heartbeat `state/fee_sniper_heartbeat` stale >300s → kill+revive |
| flop-loop, flop-loop-02..10 | 10 | `bash run-loop.sh --daemon` | watchdog: missing → revive (no heartbeat kill for main loop) |
| flop-faucet, flop-faucet-02..10 | 10 | `bash faucet-loop.sh` | watchdog: missing → revive; `state/faucet_loop_active` stale >600s → kill+revive |
| flop-dash | 1 | serve-dashboard-auth.py 8080 127.0.0.1 dashboard | watchdog revive |
| flop-dash-pub | 1 | serve-dashboard-auth.py 27117 0.0.0.0 dashboard | watchdog revive |
| tailscaled | 1 | (outside watchdog) | external revival |

Total 25. Watchdog also runs **hourly** scan+reclaim: background, own flock
(`logs/watchdog-reclaim.lock`, non-blocking skip), sequential per agent
01→10: `flock -w 30 state/known_channels.lock -c "timeout 120 node
find-channel-by-tx.mjs --scan '' 30; timeout 180 node reclaim-timeout.mjs
--live"`. Note: scan runs even with empty known list (stranded-unrecorded
case). Single watchdog covers all 10 agents (#51); 02–10 watchdog copies
were deleted — Rust must not resurrect per-agent watchdogs that revive
agent-01 sessions.

Singleton locks (flock, lifetime of daemon, second instance exits):
main loop `state/loop.lock`, faucet `state/faucet-loop.lock`, fee-sniper
`/opt/flop-fee-sniper.lock` (fcntl). Wrapper/reclaim/scan children must be
spawned with lock FD closed (`9>&-`) or they inherit and hold the daemon
lock after daemon death — parity trap.

Daemon startup stagger: main loop `cksum(AGENT)%120`s, faucet
`cksum(ADDR)%30`s — de-synchronises fleet. Cycle sleep =
LOOP_INTERVAL_SECS + jitter(0..15), interruptible every 5s by fee-dip
trigger. One cycle runs in a subshell: a fatal error kills the cycle, not
the daemon. UTC date recomputed every cycle (log rotation).

**Cadence discrepancy [verify-live]:** agent-01 run-loop-wowo.sh sets
LOOP_INTERVAL_SECS=120; build-agents-02-10.sh generates 30 for 02–10.
Which value is live on wowo for friends is not established from master
files. This is a 4× polling difference — confirm before parity/CPU work.

## 2. HTTP integrations

All unauthenticated GETs send `User-Agent: Mozilla/5.0` (except dashboard
live fetch: `flop-dashboard/1.0`; faucet claim via curl in claim script).
No API keys anywhere. Failure = empty/invalid → keep last-good snapshot,
never overwrite with empty; spend gates fail closed.

### 2.1 Per-agent, per main-loop cycle (~11–13 requests/agent/cycle)
Cycle order: identity → mintfleet → balance → vouchers → faucet-report →
offer_scan → spend_plan → reclaim → write_status/dashboard.

| # | Endpoint | Timeout | Fields used | Failure handling |
|---|---|---|---|---|
| 1 | GET flop.mintfleet.app/api/lookup?address=SS58 (mintfleet-lookup.sh) | 10s | freeFlop, agentVoucher, refillUnlocked, nextAction; raw JSON saved to state/mintfleet-lookup.json (feeMultiplier, feePaused read later) | keep last-good state; log WARN |
| 2 | GET testnet.flopscan.io/api/accounts/SS58 | 30s | balance\|free\|total (planck if >10000) | → CLI balance → MintFleet fallback; zero needs CLI confirm |
| 3 | GET testnet.flopscan.io/api/accounts/SS58/vouchers | 30s | streams[]/recent[] totalUnits\|amount\|units\|value, instrument, mints, first/lastBlock | keep last-good voucher_units; MintFleet fallback; error body keeps voucher_detail |
| 4 | GET flopmesh.com/api/session-offers | 30s | data[]: offer{miner,modelHash,minEscrow,maxDuration,model}, model_slug, endpoint, venue, routable, capacity_free_slots/fits | keep last-good flopmesh-offers.json (valid-JSON only replace) |
| 5–7 | GET mailbox.testnet.flop.network/api/session-offers?limit=100&offset=0,100,200 | 30s ea | data[]: offer{miner,modelHash,minEscrow,maxDuration}, onChainFacts{active,blacklisted,reliability{settledCount,timeoutCount,recentPaidSettlementAt}} | page dropped if data not list; merged 300 rows → mailbox-offers.json |
| 8 | GET flopmesh.com/api/miners | 30s | data[]: miner, endpoint, model, modelHash | keep last-good |
| 9 | GET flop-catalog.firstset.xyz/v1/miners | 30s, cached 30min/agent | miners[]: account, model, modelHash, endpoints[{origin,status,model}] | keep cached catalog-miners.json |
| 10 | GET live.138-201-203-184.sslip.io/pick?model=qwen/qwen3-{14b,8b,4b}&flop=1 (try in order until miner+endpoint+model) | 20s ea | miner, model, endpoint, rpc, min_escrow_flop\|max_flop, waiting, in_progress, network_open_fee_flop_now | keep last-good live-pick.json; stale >180s never reused for force; fee age gates separate |
| 11 | GET flop-catalog.firstset.xyz/v1/pick?model=Qwen/Qwen3-14B&max_escrow=<cap planck> | 20s | pick+fallbacks[]: account, origin, modelHash, price{minEscrow,maxDuration,seenAt}, ready24h, latencyMs | choices cleared this cycle; ready≥0.55, escrow≤cap, dur≥600, dedup, top5 |
| 12 | GET flop.mintfleet.app/api/miners (miner note, only pre-spend) | 10s, cache 120s | miners[]: miner, ready, freeSlots, name | informational only, never blocks pick |

Offer merge (cheapest.json): join mailbox↔flopmesh/catalog **by miner**
(never enclaveKey); mailbox minEscrow/maxDuration override flopmesh;
drop blacklisted/inactive, capacityFits=false, freeSlots≤0, escrow>cap,
duration<600; sort mailbox-present → dur≥1200 → 14B → recentPaid≤30min →
settleRate → escrow; top 30 (low-balance re-sort BEFORE truncation:
affordable minEscrow≤0.5 first); force_candidates = minEscrow≤0.8 top30.
Known 14B hash fallback hardcoded. chosenEscrowNormal=max(0.6,min),
Low=max(0.5,min).

### 2.2 Per-candidate spend gates (catalog ≤3 gated, offer ≤8 gated)
| Endpoint | Timeout | Rule |
|---|---|---|
| GET testnet.flopscan.io/api/miners/<miner> | 15s | skip (cool 120m) if blacklisted/isActive=false/availability=unavailable; skip (cool 10m) if refunds≥payments in 2h (escrow-filtered), ≥50 open sessions, or calibrated free capacity cap−reserved <6000 G_n/s (only when reserved>0 — fail-open otherwise); API down/error → pass (probe+live-offer still gate) |
| POST <miner-endpoint>/session/info-proof {challenge: 64-hex} | 15s | require ready=true; genesisHash if present must equal 918abd58…cfd800; model slug match if present; fail → cool 45m |
| CLI session offers (mailbox indexer) — §3 | 90s | live minEscrow/maxDuration binding; empty → cool 10m |

### 2.3 Faucet (per agent, dedicated loop, ≥30s pace always)
- POST faucet.flop.network/v1/testnet/agent-claims
  {address, nonce, signature, async:true}; signature = ed25519 over
  `flop-faucet-agent/v1|<genesis>|<addr>|<nonce>`, hex 0x-prefixed.
  curl -m 30, headers parsed for Retry-After (seconds or HTTP-date).
- GET …/agent-claims/status with `Authorization: Bearer <receipt>`
  (receipt URL origin+path validated: https faucet.flop.network
  /v1/testnet/agent-claims/status only), curl -m 15.
- Response fields read from top-level/details/error, snake+camel:
  status/state, reasonCode/reason/code, queue, action,
  retryAfterSeconds variants, nextEligibleAt, nextFreeAt, receipt/
  receiptToken, amount/amountFlop/grantFlop (planck if >10000), txHash.
- Grant verification: GET MintFleet lookup freeFlop after 60s sleep;
  verified if amount>0 and free≥amount/2, or delta vs pre-balance ≥0.1,
  or (no pre) free>0; unverifiable → delete claim, keep claiming, no park.
- Proxies: proxies.txt (box-only, mode 600, symlinked fleet-wide,
  `user:pass@ip:port` lines) via HTTPS_PROXY/HTTP_PROXY env to claim
  script only. Claim-only, only when direct ip-locked. Fleet-shared
  cooldowns /opt/flop-fleet-proxy-cooldowns.json (+ legacy per-agent
  state/proxy_cooldowns.json read-merged), keyed by host:port, flocked.
  Random non-cooled proxy (faucet-loop); main loop's old round-robin
  proxy_next/state/proxy_index is dead code path (faucet_attempt no
  longer shoots) — do not reimplement as live behaviour.
- Cadence: pace_sleep = max(30, requested) + jitter 0..10, heartbeat
  rewritten ≤60s chunks; blocked_until/nextAt waits in ≤60s chunks.

Faucet outcome matrix (claim script parseOutcome + faucet-loop):
queued (202/receipt/already_queued) → poll receipt only, keep nonce+egress;
granted (200 + success/included/finalized/grant/granted/paid) → verify
delta, 300s pause, delete claim; reusable refused (faucet_busy+queue busy,
daily_cap, agent_daily_cap, any 429, ip_*) → same nonce, nextAt =
max(nextEligible, nextFree, now+retry); terminal (agent_spend_missing,
nonce_reused, transfer_failed, invalid_signature/address, not_eligible,
faucet_busy without queue, 4xx≠408, 502 transfer_failed) → higher nonce
next shot (daily caps are terminal-for-claim but reusable-nonce — both
flags matter); unknown 5xx/transport → preserve nonce+receipt, retry
(signing_held/transfer_preparation_failed/indexer_unavailable retry 60,
low_balance 300, else 30). Loop layer: ip_* 429 cools egress
retry clamped 30..86400 fleet-wide + rotate; non-ip 429 same nonce/egress
wait clamp 30..300; agent_spend_missing backoff ≥300 + faucet_needs_spend
(cleared on proven settlement); other 403 pace retry; 401 pause 3600;
503/faucet_busy wait clamp 30..300; status 0/no-JSON = local error —
proxy NOT cooled, egress kept. Sticky egress absolute for in-flight/
reusable: cooled/missing sticky proxy or locked sticky direct → wait,
never fall through. Nonce = epoch-ms monotonic (state/last_faucet_nonce,
+1 if clock not ahead), persisted in faucet_claim.json as
submitted_unknown BEFORE POST.

### 2.4 Shared / fleet-wide
- Fee-sniper (1 instance): MintFleet lookup for agent-01 every 30s
  (feeMultiplier normalized /1e18 if >1e12, fee=0.0118×mult, feePaused),
  live-pick fee every 60s (14b→8b→4b, fee field only). curl --max-time 10,
  subprocess timeout 15. Writes /opt/flop-fee-state.json atomically every
  poll {fee,mult,ts,ok,reason,sources{mintfleet,livepick}}; ok=false if
  mintfleet missing, feePaused, mult>45, live stale >90s, sources disagree
  >20%. Effective fee = max(both). Dip trigger: fee≤0.24 in 2 of last 3
  ok polls → wake ONE low-balance agent (order 04,08,07,10), ≥240s
  spacing, one outstanding fleet-wide, TTL 600s, episode hysteresis ends
  fee>0.29, one trigger/agent/episode, 30min per-agent cooldown
  (state/fee_<kind>_last_trigger). Eligibility rechecked: low_balance_
  enabled, refill≠true, 0.55+fee≤balance<3, attempts<24, not paused, not
  in registry, registry distinct agents <5 (unreadable → fail closed).
  Reclaim wake: mult ≤ clamp(0.85×bal/0.015016, 3.5, 5.5) sustained 2of3
  → order 02,03,05,09; balance<0.3, tracked known_channels non-empty,
  not paused; episode ends mult>7.5. Trigger file state/fee_dip_trigger
  `kind=… fee=… mult=… ts=…`; loop consumes ≤600s old, else expires.
  Test-threshold file /opt/flop-fee-sniper-test-threshold (one test
  trigger) — Rust parity: keep or explicitly drop with operator note.
  Episode state /opt/flop-fee-sniper-episode.json.
- Dashboard server /api/live: per browser poll (page polls 5s) fetches
  flopscan account + MintFleet lookup server-side, 10s timeout each,
  falls back to state files. **AGENT_SS58 hardcoded agent-01** in
  serve-dashboard-auth.py — only correct because only agent-01 serves;
  Rust must derive from agent dir or keep agent-01-only serving explicit.
- Wrapper pre/post: flopscan account before/after + transactions after
  (30s), MintFleet fallback for before-balance.

### 2.5 Chain RPC (WebSocket)
wss://flop-testnet-rpc.publicnode.com everywhere (FLOP_RPC_URL/RPC env).
wss://testnet.flop.network 429s from wowo egress and SDK retries forever
(hang, not fail) — every chain call needs an external timeout. Live-pick
may supply its own rpc for force path.

## 3. Node CLI invocations

CLI = $FLOP_DIR/cli/node_modules/.bin/flop (symlinked shared cli/ for
02–10), --network testnet. Password only via --password-env naming an env
var (FLOP_SESSION_PW wrapper, FLOP_PW faucet/build); never argv, never
logged. Keystore: keys/agent-NN.json (exactly one agent-*.json per dir),
keys/.password mode 600, keys/.identity two plain lines SS58/DID (no
prefixes — #50), keys/ dir 700.

| Call | Where | Timeout | Output parsed / errors |
|---|---|---|---|
| flop --version; flop keys inspect <keystore> | identity, cached 6h (state/identity_verified_at, only on match) | none explicit (!) | version log (want 0.12.1); inspect must contain AGENT else WARN every cycle |
| flop --rpc URL balance AGENT | balance fallback / zero-confirm | 120s | `free <planck>` regex → /1e18 6dp; else unknown |
| flop --rpc URL session offers --miner M --model-hash H --precision 2 --max-flop CAP --indexer https://mailbox.testnet.flop.network --json | live_offer_check per candidate | 90s | offers/data list, minEscrow (planck-aware), maxDuration≥600; best = dur≥1200 then escrow (low: escrow≤0.5 first) |
| flop --rpc URL --keystore K --password-env FLOP_SESSION_PW session run --miner --model --endpoint --via offer\|force --max-flop ESC --rpc-timeout 60000 --max-duration 600..1200 --max-tokens 1536 --prompt P --json, env FLOP_INDEXER_URL=mailbox | wrapper | 1800s hard | stdout→session.json (tee), stderr→session.stderr.log; exit 124=timeout (may have settled); error classes from text: fee_ceiling ("exceeds ceiling"/"fee multiplier"), discovery_503, nonce_used, no_live_offer, opened (channel present) |
| flop keys generate --type ed25519 --name flop-agent-NN --out K --password-env FLOP_PW --json | build-agents only | — | .gen.json/.gen.err; inspect → address → DID did:key:z+base58(0xed01‖pubkey) |

Wrapper guards (last line of defence, re-validated): MINER/MODEL/ENDPOINT
(https only)/MAX_FLOP/PROMPT required; VIA offer|force;
0.5≤escrow≤cap≤2.5, 0<fee_est≤fee_max≤1.0, 600≤duration≤1200;
CONFIRM_SPEND=yes; balance (flopscan→MintFleet) known and ≥escrow+fee
else refuse (reserve NOT rechecked in wrapper — loop owns reserve);
DRY_RUN=1 prints command, reads no password. TIMEOUT_SECS and MAX_TOKENS
are hard-overridden to 1800/1536 regardless of env. Prompt: 3-pool ~900
words, index = spent_today % 3, PROMPT_TEXT overrides.

Node helper scripts (claim-deps/node_modules: @polkadot/api, keyring,
util-crypto; symlinked into 02–10):
- claim-async-faucet.mjs --submit --nonce N | --status, --keystore,
  --password-env, --address. Lock state/faucet_claim.lock O_EXCL, 10s
  wait, stale >180s stolen, released on exit. Claim file mode 600 atomic
  rename. Address mismatch keystore vs --address → refused status 0.
  Receipt/signature never printed/persisted. One JSON line out:
  {ok,status,reason,reasonCode,queue,action,amount_flop,
  retry_after_seconds,claim_status,reusable,next_eligible_at,next_free_at}.
  Caller timeout 180s.
- reclaim-timeout.mjs [--live] (dry-run default, no state mutation):
  ApiPromise WsProvider (no connect timeout in script — caller timeout
  180s is the guard; parity: add connect timeout in Rust, keep caller
  timeout). Reads head, transactionPayment.nextFeeMultiplier,
  system.account free, computeChannel.channels(id) per known channel.
  Submits computeChannel.timeout / expireForceOpen (pendingAck past
  ackDeadline) / finalize (challengeEnd passed); closed → drop;
  not-ours/not-on-chain/bad-id → drop/skip; Open past openedAt+sla.
  maxDuration only. Fee: paymentInfo quote, cumulative budget
  min(1.0, 0.85×free), dispatch errors count against budget+cap,
  max 3 submits/run, wait in-block/finalized/dispatch-error 120s →
  submitted_unknown keeps tracking + 1h dedup window; included →
  reclaimed_channels.json + drop known + refresh balance/reset feesSpent.
  Merge-on-write both files. JSONL logs/reclaim-<day>.log.
- find-channel-by-tx.mjs <tx> <agent> <blockHash> | --scan '' 30:
  60s WS connect race; flopscan transactions (30s AbortSignal),
  non-array → exit 1 without touching known_channels; opens =
  computeChannel openChannel*/forceOpen, sender=agent, success≠false,
  top 30; system.events.at(blockHash) ChannelOpened/ForceOpenRequested
  [channelId,agent,miner,…]; confirm channel exists, not closed, ours;
  merge-on-write known_channels. Caller timeouts: watchdog 120s,
  wrapper fallback 90s (guarded `|| true`, must not change wrapper exit).

## 4. Guards — exact values & enforcement points

| Guard | Value | Notes |
|---|---|---|
| Attempts/day/agent | 24 UTC | counted pre-wrapper in begin_spend_attempt; date rollover via last_spend_date |
| Escrow cap | 2.5 | loop SPEND_MAX_ESCROW_FLOP + wrapper hard cap≤2.5 + catalog max_escrow planck + live-offer --max-flop |
| Escrow floor | 0.6 funded / 0.5 low-balance | low only if enabled (env LOW_BALANCE_ENABLED=1 or state/low_balance_enabled) AND refill≠true AND 0.49≤bal<3; prefer 0.6 when ratio_floor<0.6 and covered |
| Reserve | 1.2; effective 0.05 if bal<3 | spend_covered: floor≤esc≤cap AND bal≥esc+fee+reserve, rechecked per candidate incl. live terms |
| Funded target | min(cap, bal−fee−reserve) if ≥ratio_floor else ratio_floor; ratio_floor=max(floor,2×fee) | low-balance never inherits target |
| Fee cap | 1.0 hard + fee≤50% escrow | fee_too_high also rejects esc≤0/fee≤0/unparseable |
| Fee estimate | live-pick network_open_fee_flop_now ≤180s old and ≤1.0; else MintFleet mult ≤300s: fee=0.05 if mult<2 else max(0.05,0.0118×mult×1.02); stale/none → refuse (fail closed, no hardcoded 0.15) | mult normalized /1e18 if >1e12, valid 0<mult≤1000 |
| CLI ceiling | refuse pre-attempt if mult≥49 (fresh: sniper state ≤90s ok, else MintFleet ≤300s); rechecked in run_spend_session | no attempt/cooldown/failure burned |
| Fresh-fee recheck | ≤60s fee (sniper state ok, else tight live estimate 60/60) immediately pre-attempt; low: abort if missing or fee>0.25 or fee>bal−esc−reserve or ratio fail; funded: abort only fee>1.0 or mult≥49 | abort releases registry, counts nothing, falls to next candidate |
| 3-fail pause | 3 consecutive proven failures → spend_paused_until +1800s, counter reset; settled resets + clears faucet_blocked_until/needs_spend; unknown/preopen neither | |
| Miner blacklist | failed≥3, settled=0, last fail <24h → skip all paths | outcomes only from proven settled/failed |
| Miner cooldowns | failed session 120m; gate hard-skip 120m / soft (refunds/saturation/capacity) 10m; probe fail 45m; no live offer/hash 10m; preopen no_live_offer/nonce_used 10m | cooled_miners.json {miner: expiry epoch}, flocked, expired pruned on write |
| Capacity | free calibrated ≥6000 G_n/s when reserved known; live-pick in_progress<5, waiting<10; ≥50 open sessions skip | §2.2 |
| Registry | max 5 distinct other agents, TTL 1900s, claim before wrapper, release after (also on recheck abort); corrupt → quarantine .corrupt.<ts> + rebuild; lock timeout 10s → skip candidate (fail closed) | /opt/flop-fleet-miner-inuse.json {miner:{agent,expires,claimed_utc}} |
| Session shape | duration clamp 600..1200 (live-pick force fixed 1200), max-tokens 1536, ~900-word prompt, wrapper 1800s, rpc-timeout 60000 | |
| Catalog path | ≤5 choices, ≤3 gated attempts, ready24h≥0.55, mailbox-snapshot presence required before gates | |
| Offer path | ≤30 candidates, ≤8 gated attempts, mailboxPresent required (skip ungated, log first 3) | |
| flopmesh-force | DISABLED unless FLOPMESH_FORCE=1 (proven dead, 8 sessions 0 settles); escrow 0.8, ≤4 candidates | keep disabled in Rust |
| Reclaim | max 3/run, fee budget min(1,0.85×free) cumulative | §3 |
| Faucet | pace ≥30s, grant pause 300s, spend-missing ≥300s, 401 3600s | §2.3 |
| Dry-run | DRY_RUN=1/--dry-run: no claim/spend/reclaim tx; reads+logs only; wrapper DRY_RUN prints command | CONFIRM_SPEND≠yes = plan-only |

Spend path order: catalog-14b (offer) → live-pick-force (fresh ≤180s) →
signed-offer → flopmesh-force (disabled). First counted attempt ends
spend_plan for the cycle (one session/cycle/agent max).

Outcome classification (finish_spend_attempt): settled iff last_session
settle_tx/cooperative within attempt window (finished≥started−5) OR
MintFleet voucher delta >1e-6 OR refill false→true; preopen classes with
no channel → no miner blame; rc=0 no proof → unknown; rc=124 with channel
→ unknown; else failed (record+cool 120m+3-fail count).

## 5. State / log / dashboard files

Per agent dir /opt/flop-agent[-NN]/ (BASE from script dir / FLOP_DIR;
**never** hardcoded agent-01):

state/ scalar files (state_put = tmp+rename, no fsync): balance,
balance_source, vouchers ("streams recent units"), voucher_units,
voucher_source, mintfleet_balance/vouchers/refill_unlocked/next_action/
updated, fee_estimate, fee_estimate_source, fee_multiplier_normalized,
low_balance_eligible, last_spend_date, spend_count_today,
last_spend_started_at, last_spend_decision, consec_failures,
spend_paused_until, identity_verified_at, spending_wallet_verified,
last_faucet_result, faucet_loop_active (heartbeat epoch),
faucet_blocked_until, faucet_direct_blocked_until, faucet_egress_key
(direct|host:port), faucet_needs_spend (existence+epoch), last_grant,
last_faucet_nonce, proxy_index (dead), fee_dip_trigger,
fee_low-balance_last_trigger / fee_reclaim_last_trigger,
fee_sniper_heartbeat (agent-01 only), low_balance_enabled (existence flag).

state/ JSON: cheapest.json, flopmesh-offers.json, mailbox-offers.json,
flopmesh-miners.json, catalog-miners.json, catalog-pick.json,
catalog-choice.json, catalog-choices.json, live-pick.json,
mintfleet-lookup.json, mintfleet-miners.json, voucher_detail.json,
cooled_miners.json, miner_outcomes.json {miner:{settled,failed,last,
last_utc}}, spend_snapshot.json {label,miner,escrow,*_before,started_at},
last_session.json {exit,miner,model,escrow,duration,fee_estimate,
balance_before/after,channel,settle_tx,error_class,cooperative,
started_at,finished_at,via,endpoint}, faucet_claim.json (600; address,
nonce,status,reason,reasonCode,reusable,retryAfterSeconds,nextAt,
nextEligibleAt,nextFreeAt,receipt?,receiptUrl?,submittedAt,updatedAt),
known_channels.json [{id,first_seen_utc,miner,recovered_from?}],
reclaimed_channels.json [{id,txHash,at_utc,head,via,feeFlop,status}],
proxy_cooldowns.json (legacy).
Locks: loop.lock, faucet-loop.lock, faucet_claim.lock (O_EXCL file),
known_channels.lock, cooled_miners.lock, miner_outcomes.lock.

logs/: loop-<day>.log (daemon stdout), flop-loop-<day>.jsonl
{ts,level,msg}, status-<day>.md, faucet-loop-<day>.log (JSONL {ts,msg}
but dashboard stats parser greps text patterns — format is load-bearing),
faucet-raw-<day>.log, reclaim-<day>.log (JSONL), fee-sniper-<day>.log,
watchdog-<day>.log + watchdog-reclaim.lock.
sessions/<UTCstamp>-<miner8>/: command.txt (no password), session.json,
session.stderr.log, flopscan-before/after.json, flopscan-txs-after.json.
dashboard/status.json (schema in write_status: generated_utc, agent, did,
balance_flop, vouchers_streams_recent, voucher_units, voucher_detail,
mintfleet_*, *_source, last_session{dir,miner,model,escrow_flop,channel,
settle_tx,cooperative,reply≤240,balances}, last_faucet_result,
next_faucet_window_utc, last_spend_decision, spending_wallet_*,
cheapest_offers, dry_run, explorer, altare_server) + dashboard/index.html
(dashboard.py render, x-posts.json section, live/fleet JS polling
/api/live /api/logs /api/fleet every 5s) — written non-atomically
(open("w")): readers can see torn files; Rust should write atomically
but keep schema/paths.
.dashboard_pw_hash (salt$sha256(salt+pw), user flop), proxies.txt (600,
symlink), cli/ + claim-deps/ symlinks, keys/ (700).

Fleet shared (/opt/): flop-fleet-miner-inuse.json (+.lock),
flop-fleet-proxy-cooldowns.json (+.lock), flop-fee-state.json,
flop-fee-sniper-episode.json, flop-fee-sniper.lock,
flop-fee-sniper-test-threshold (operator test file).

Dashboard API (both ports, Basic Auth 401 + WWW-Authenticate):
GET /api/live {ts,balance,balance_source,vouchers,voucher_source,
refill_unlocked,next_action}; GET /api/fleet {ts,agents[{num,up,address,
balance,vouchers,faucet,next_claim,last_spend,next_action,generated_utc,
age_secs,error?}],up,total,total_balance,total_vouchers} — up = status.
json age ≤2400s, only up agents count in totals; GET /api/logs {ts,date,
stats{total_shots,grants_200,busy_503,ip_lock_429,addr_rate_429,
spend_403,timeouts},state{...direct_lock_remaining_secs},
proxy_cooldowns[{ip_port,reason,remaining_secs}],proxy_cooldown_count,
logs{faucet_loop,loop,faucet_raw,reclaim} tail150}. Static files from
dashboard/ dir. ThreadingHTTPServer. NOTE stats parser expects
"faucet-loop: shot " but current faucet-loop logs "[async] $MODE shot" —
stats may undercount today [verify-live]; parity = match current
behaviour or fix both sides deliberately, not silently.

Atomicity/locking summary: scalar state + most JSON = tmp+rename (no
fsync — crash can lose/revert; acceptable parity, fsync is an upgrade
only if it doesn't change timing semantics). Read-modify-write JSON
(cooled/outcomes/registry/cooldowns) = flock -w 10 + merge/prune +
rename. known/reclaimed = flock at call sites + merge-on-write in
scripts. faucet_claim = O_EXCL lock + rename 600. status.json/index.html
= direct write (torn-read risk). Log appends unlocked (single writer
each by design). Migration requirement: Rust reads/writes **identical
paths, formats, and lock files** so shell↔Rust rollback mid-day loses
nothing (spend_count_today, faucet_claim nonce/receipt, known_channels,
cooldowns, registry, episode, triggers all survive).

Env vars (per-agent run-loop.sh): FLOP_DIR, KEYSTORE, PASSWORD_FILE, CLI,
CLAIM_SCRIPT, SETTLED_WRAPPER, DASHBOARD_PORT, LOOP_INTERVAL_SECS,
FAUCET_TRY_INTERVAL_SECS (unused by current faucet-loop? pace is fixed
30 — [verify]), CONFIRM_SPEND, SPEND_MAX_ESCROW_FLOP, MAX_SPENDS_PER_DAY,
SPEND_METHOD (offer; force only via live-pick path internally),
FEE_MAX_FLOP, MIN_FREE_RESERVE_FLOP, FLOP_RPC_URL, AGENT, DID (02–10).
Optional: LOW_BALANCE_ENABLED, FLOPMESH_FORCE, FEE_STATE_FILE,
FLEET_REGISTRY, FLEET_PROXY_COOLDOWN_FILE, PROMPT_TEXT, DRY_RUN,
IDENTITY_CACHE_TTL_SECS, LIVE_PICK_MAX_*, FLEET_MAX_CONCURRENT,
FLEET_CLAIM_TTL_SECS, BASE_DIR/STATE_DIR/LOG_DIR/DASH_DIR, FLOP_BASE,
FLOP_ADDR. config.env.example is stale vs live guards (30s/20 tries
wording) — do not use as spec.

Deploy: deploy-to-agents.sh <master> [agents] — syntax check, read
identities (sed -n 1p/2p), sed-substitute agent-01 SS58/DID/keystore name
per agent, verify 0 empty defaults + 0 leftover agent-01, one tarball
scp+ssh (root@nl-ams03.altare.global:25339), chmod +x, remote re-verify;
operator restarts tmux services manually. Rust deploy must preserve:
identity verification gate, single-upload batching (host overload),
no restart while session running.

## 6. Highest-risk parity traps (from MISTAKES #50–56 + code)

1. Identity/path cross-wiring (#50/#51): claim/reclaim/find/dashboard/
   watchdog/keystore defaults. Test: 10 agents, distinct dirs, assert
   every write lands in own dir; grep binary/config for agent-01 SS58.
2. Faucet nonce/egress/receipt state machine (#53): §2.3 matrix; phantom
   grant; sticky egress; ip-only rotation; status-0 not cooling proxies.
3. Attempt/fee-ceiling accounting (#55): ≥49x and fresh-fee aborts count
   nothing; preopen classes don't blame miners; funded target ≠ minimum.
4. Guard split-brain (#56): one config source; startup dump of all guards;
   wrapper-equivalent hard validation inside Rust spend path.
5. Herding (#52): registry fail-closed, busy thresholds, candidate
   iteration (catalog 3 / offer 8), stagger, one outstanding sniper trigger.
6. Binding vs snapshot terms (#53): mailbox live check, join by miner,
   low-balance pre-truncation sort, catalog stale-price tolerance.
7. Unknown≠zero / last-good (#30/#39 class): balance, vouchers, fee,
   dashboard live fallback, scan non-array bail.
8. Channel-id recovery: near-"channel" rule + event fallback + stderr
   fallback; merge-on-write; submitted_unknown dedup; dispatch-error
   fee counting.
9. Lock FD inheritance (9>&-), singleton locks, heartbeat stale-kill
   only for faucet (600s)/sniper (300s), not main loop.
10. FixedU128 normalization exactly once (mult>1e12 → /1e18); planck
    detection >10000; fee coefficients 0.0118 (open, +2% planning in
    loop; sniper uses bare 0.0118; low-balance-spend.sh diagnostic uses
    stale 0.0125 — diagnostic only, do not copy) vs 0.015016 (timeout).
11. Dashboard auth/ports/API schema + agent-01-only serving assumption;
    faucet stats log-format coupling.
12. RPC 429-hang: external timeout on every chain/CLI call; PublicNode
    default; live-pick rpc override only for force.

## 7. Parity checklist + acceptance tests

Staging (no live spend/claim; fixtures + fake endpoints):
- [ ] Config: single source; guard dump matches §4; per-agent identity
      from own keys/.identity+keystore, mismatch = refuse start.
- [ ] 10-agent isolation test: no cross-dir writes (inotify/strace or
      before/after tree diff), no agent-01 strings in 02–10 configs.
- [ ] Golden-cycle test: recorded HTTP fixtures (flopscan, MintFleet,
      flopmesh, mailbox 3 pages, catalog, live-pick) → cheapest.json /
      catalog-choices / decisions byte-equivalent in substance (order,
      escrows, skips) vs shell on same fixtures, funded + low-balance.
- [ ] Guard unit tests: every §4 boundary (24th/25th attempt, escrow
      0.5/0.6/2.5, reserve bal 2.99/3.0, fee 1.0/50%/mult 48.9/49,
      target partial-affordability example bal3.79 fee0.44→2.15,
      3-fail pause, blacklist 24h edge, capacity 6000, registry 5th/6th).
- [ ] Faucet state-machine tests: full §2.3 matrix with fake claim
      endpoint (queued, busy±queue, caps, ip/non-ip 429, 403s, 401, 503,
      transport drop after POST, receipt poll grant/refuse, phantom
      grant) asserting nonce/egress/nextAt/claim-file transitions.
- [ ] Outcome classification tests: settle_tx in/out of window, voucher
      delta, refill flip, preopen classes, rc124+channel, rc0 no proof.
- [ ] Reclaim tests (fake chain): open/pendingAck/challenge/closed/
      not-ours/tx-hash-id, fee budget, 3-cap, dispatch error, unknown
      inclusion dedup, merge-on-write under concurrent writer.
- [ ] State compat: shell-written state dir → Rust dry-run cycle →
      shell cycle; and reverse; spend_count/claim/known/cooldowns intact.
- [ ] Dashboard: auth 401/200 both ports, /api/live|fleet|logs schema,
      fleet up-age 2400s, totals only-up.
- [ ] Watchdog: kill each session type → revived ≤60s; stale faucet/
      sniper heartbeat → restarted; main loop not heartbeat-killed;
      hourly scan+reclaim flock skip; singleton second instance exits.
- [ ] Dry-run/shadow: DRY_RUN cycle sends zero POST/claim/spend/reclaim
      (assert via fake-endpoint request log); shadow mode = read-only
      polling + decision log diff vs shell, no state writes to live dirs
      (separate shadow state root), ≥24h including a fee dip + spike.

Live switch gates (all required):
- [ ] No session running fleet-wide (registry empty + no wrapper/CLI
      session processes + last_session finished) and no queued faucet
      claim mid-poll that would be orphaned (or claim files handed over
      intact — they are, by state compat, but verify nonce/egress).
- [ ] Backup: full /opt/flop-agent* state+keys+configs tarball taken and
      **restore-tested** on staging (not just created).
- [ ] One-command rollback: single script restores shell tmux topology
      (25 sessions) + state compat verified; rollback drill timed.
- [ ] Watchdog supervision: Rust processes under same watchdog rules
      (session names, heartbeats) or watchdog updated atomically with
      rollback covering it.
- [ ] Canary: one friend agent first (not agent-01, not low-balance
      dip candidate), ≥1 full cycle + faucet shot observed; then fleet.
- [ ] Guard dump + attempts_today continuity checked post-switch per
      agent; dashboard 401 local+public; fee-sniper state fresh ≤60s.
- [ ] Abort criteria pre-agreed: any cross-agent write, attempt-count
      jump, faucet nonce change on reusable refusal, or spend without
      live-offer check → immediate rollback.
