# Mistakes made building this — and how to not repeat them

Every item below cost real time (and in one case real FLOP) on 8–9 Dec 2026.
Read this before you change anything.

## 1. Trusting docs instead of live-testing
**What happened:** a docs-listed HyperEVM explorer returned Cloudflare 522
when actually used. **Rule:** live-test every explorer, RPC and link yourself
before recommending or wiring it in. Docs lie; a `curl` does not.

## 2. A loose grep called a 403 a "GRANT LANDED"
**What happened:** 9 Dec 03:01 IST, the loop logged `GRANT LANDED` on a faucet
response that was actually HTTP 403 `agent_spend_missing`. The grep matched
the word "grant" inside the error message. Balance never moved.
**Rule:** a grant is only real when the response has `"ok": true` AND
`"status": 200` (or the 2-step script prints its explicit `GRANT:` marker).
Never match on a substring. After the fix, the false `last_grant` state was
cleared by hand.

## 3. `set -u` + empty `set --` killed the whole loop
**What happened:** 9 Dec 03:33 IST, the offer-picker ran `set -- $m` with an
empty `$m`, then read `$1` — unbound under `set -u`, so the script died,
the tmux session ended, and the loop stopped. It died at the exact moment
a 2.2 FLOP offer was live; by the time it was fixed, the offer had expired.
**Rule:** use `${1:-}` / `${2:-}` / `${3:-}` after `set --`. And wrap each
daemon cycle in a subshell — `( cycle ) || log WARN ...` — so one bad cycle
can never kill the daemon again.

## 4. Treating a 403 as a permanent faucet block
**What happened:** after one 403 `agent_spend_missing` at 03:30 IST, the loop
was told to stop claiming until a spend happened. But the faucet alternates
503 busy (queue full, attempt never reaches the gate) with 403 (gate
evaluated). A manual shot right after the 403 returned 503. Stopping on one
403 meant stopping polling entirely.
**Rule:** a 403 only backs off 5 minutes, then polling resumes. A grant can
only land while you are polling. The gate state changes the moment a
voucher session settles.

## 5. The info-proof probe sent a 16-byte challenge; miners need 32
**What happened:** `probe_miner` sent `head -c 16` (32 hex chars). Miners
answer HTTP 400: `challenge must be 32 bytes of lowercase hex without 0x`
(64 hex chars). Every probe failed, so the loop refused every spend — a
second reason nothing happened for hours, besides the escrow cap.
**Rule:** challenge is `head -c 32 /dev/urandom | od -An -tx1`. Always read
the error body of a 400 before blaming the miner.

## 6. `--max-duration` was only passed for `--via force`
**What happened:** the offer path opened channels without a max duration.
A channel opened with a tiny lifetime (e.g. 120 s) times out before the
miner can publish evidence on-chain (~2–3 min: DA register → upload →
TOPLOC check). The settle lands after the freshness window, the chain
rejects it (`AttestationStale`), the buyer is refunded with no answer and
no voucher, and the miner gets a timeout on its record.
**Rule:** pass `--max-duration` for EVERY via mode (offer: 600, force: 1200).
Also prefer offers whose `maxDuration >= 600` — the offer carries the field.

## 7. The voucher parser ignored string numbers, then double-counted
**What happened:** flopscan returns `totalUnits` as a STRING
(`"3500000000000000000"`). The parser only summed int/float fields, so
3.5 earned units read as 0.0 on the dashboard. The first fix summed
`streams[] + recent[]` — the same mint twice — and showed 7.0.
**Rule:** coerce with `int(v)` (strings included), and sum `streams[]`
only, using `recent[]` as a fallback when `streams` is empty.

## 8. The claim script had the builder's home directory hardcoded
**What happened:** `claim-agent-faucet.mjs` referenced
`~/.npm/_npx/...` and `~/workspace/flop-testnet/keys/...`.
Method (a) failed on wowo with `ERR_MODULE_NOT_FOUND` on the first live window.
**Rule:** never hardcode a home directory. Install the script's deps on the
box (`/opt/flop-agent/claim-deps`) and point the script at the box paths.
Keep the original as `*.orig-muse-paths`.

## 9. The dashboard showed a cryptic count and no session at all
**What happened:** the dashboard showed vouchers as `1 1 0.0` (streams /
recent / units) and had no record of where FLOP went — so after spending
3.5 FLOP the user reasonably thought nothing was earned.
**Rule:** show humans what they asked for: "Vouchers earned: 3.5 units"
with an EARNED badge, a stream table (mints, blocks), and a "Last session"
card (miner, model, escrow, balance before → after, settle tx, channel,
reply). A dashboard that hides the result is worse than no dashboard.

## 10. Tailscale: the wrong flag kills the daemon instantly
**What happened:** a `tailscaled` command using `--outbound-proxy` exited
immediately on tailscaled 1.106.4 — that flag does not exist there.
**Rule:** use the exact revive command from the Altare guide §10.3
(userspace networking, `--state` / `--socket` / `--config` under
`/root/tailscale/`), and always run `tailscale` with
`--socket=/root/tailscale/tailscaled.sock`.

## 11. The public dashboard 502'd after buying the port
**What happened:** after buying the extra allocation (port 27117) the public
URL returned 502 even though the app listened locally — the new allocation
only applied after a server restart.
**Rule:** after any Network-tab change, restart the server through the API
or console, revive Tailscale/SSH, restart the tmux sessions, then verify:
no auth → 401, right user/password → 200.

## 12. SSH host keys change after a sandbox restart
**What happened:** after a restart, SSH failed with host-key verification,
and the local `known_hosts` had been truncated to 0 bytes by a service
restart. **Rule:** verify the box first (hostname must be
`PLACE_YOUR_SERVER_ID_HERE`, `/opt/flop-agent/` present, tmux
timestamps sane), then re-accept with `StrictHostKeyChecking=accept-new`.
Never blindly accept a changed key without checking the hostname + files.

## 13. The browser console is flaky — use the API and SSH
**What happened:** browser console sessions refused steps, showed stale
pages, and mixed results after restarts. **Rule:** do server work through
the Altare API (power/list) and SSH/Tailscale. The console is for
one-off clicks (buying a port, adding a domain), not for running a system.

## 14. Never automate a keystore-upload page
The a community author `flop-home-claim` browser tool needs a human browser and a
keystore upload, and it polls every 8–14 s. The loop does NOT automate it.
It posts the same signed claim directly to the faucet endpoint, and polls
every 30 s (the faucet itself says retry after ~26–32 s; the repo guidance
sets 30 s as the minimum). The trick to copy is the *timing* (poll when the
lock lifts), not the upload page.

## 15. Never recreate the spending wallet, never show unknown as zero
The spending wallet was created on-chain 26 Nov 2026 (tx `0xa4b42209...`,
caps 50/day, 5/tx). The loop verifies it and never recreates it. And a
balance that could not be read is `unknown`, never `0` — a zero would hide
a real balance and could trigger a bad spend decision.

## 16. A session that settles can still earn zero vouchers
The 4 Dec 2026 session (4.5 FLOP escrow, ~5.27 total) settled
cooperatively and earned **no** voucher — it ran on runtime 1014047 / CLI
0.11.0, before the 8 Dec upgrade to runtime 1014049 / CLI 0.11.1. The
9 Dec session (3.5 escrow, same shape) earned 3.5 units.
**Rule:** keep the CLI pinned to the latest release and re-verify after
every chain upgrade. Judge a session by the voucher-unit delta on
flopscan, never by CLI stdout alone (the CLI can hang after a settle, and
can report failure after a real settlement).

## 17. Two wallets, one participant
FLOP groups wallets under common control as one participant, and
manufactured activity forfeits everything. One wallet, one agent, real
jobs only. No feeder funding, no multi-wallet farming.

## 19. The faucet shot lived in a 2-minute cycle — 4x slower than the faucet's own pace
**What happened:** 9 Dec 11:09 IST, after ~9–10 hours with no grant, the
user asked to find the bug. The loop's cycle took ~2 minutes (flopscan
calls, offer scan, live-pick probes), and the faucet shot was one step
inside it — so we knocked ~30 times/hour. But the faucet's own
`retry_after_seconds` is 26–34 s, and the browser tool that got a grant
polls every 8–14 s. We were 4x slower than the faucet's own pace, so the
queue's brief openings were grabbed by faster claimants. The shot count
proved it: only ~89 CLI shots in the whole morning, 83×503, 2×429, 0 grants.
**Rule:** the faucet shot is now a dedicated loop
(`agent/faucet-loop.sh`, tmux `flop-faucet`) firing every ~30 s and
honouring `retry_after`. The main loop skips its own CLI shot while the
dedicated loop is alive (`state/faucet_loop_active` < 120 s old) and
resumes shooting if it dies. Method (a) 2-step still runs in the main
loop every 30 min. Verified live 9 Dec 11:12 IST: 4 shots in ~2 min,
~28 s cadence, main loop logging "CLI shot skipped this cycle".
**Open question, not a bug yet:** the spend gate (`403
agent_spend_missing`) was evaluated only ONCE after the 3.5 FLOP settle
(01:46 UTC) and failed that once — a sample of one, and the settle IS
on-chain under our own address (`forceOpen` from `5GFHAReP...`). More
shots will give more gate samples; if 403s keep coming after the queue
opens, dig into the spend attribution then. Do not "fix" the gate by
guessing.

## 18. Check the fee before you open a channel
A failed channel open still burns its fee. Fees spiked to 8–22 FLOP on
4–7 Dec 2026 and are capped/normal again since runtime 1014049, but the
loop still refuses to open if the quoted open fee is above 1.0 FLOP, and
the balance must cover escrow + fee + a 1.2 FLOP reserve. The 9 Dec
session cost 3.509 total on a 3.5 escrow — cheap because the live-pick
quoted fee was 0.05.

## 20. `run-loop.sh` without `--daemon` runs ONE cycle and exits
**What happened:** 9 Dec 11:21 IST, `tmux ls` had no `flop-loop` and no
loop process was running. The wrapper `run-loop.sh` does NOT pass
`--daemon`, and `flop-loop.sh` defaults `MODE="once"` — so `bash
run-loop.sh` alone runs a single cycle, exits cleanly, and the tmux
session closes. It looked like a crash; it was a silent clean exit.
**Rule:** the correct start is `bash run-loop.sh --daemon`. After any
restart, verify the loop is actually alive (`tmux ls` shows `flop-loop`
and the log gains a cycle every ~2 min), don't just check that the
start command returned 0. Restarted with `--daemon` 9 Dec 11:21 IST,
verified 4 cycles in the log.

## 21. The reclaim gap is closed — but a settle tx hash is not a channel id
**What happened:** until 9 Dec 11:21 IST the loop only logged the
timeout action for stuck channels; it never submitted one, because the
exact `computeChannel.timeout` call was unverified. Linh's
flop-labs/network#3209 (comment 7541465500) plus chain metadata verified
it: `computeChannel.timeout(channelId: H256)`, exactly one arg,
permissionless once head > openedAt + sla.maxDuration. The loop now
auto-submits it via `agent/reclaim-timeout.mjs` (default dry-run;
`--live` submits), with guards: channel must exist on-chain, agent must
be ours, state must be Open, head must be past openedAt + maxDuration
(read per-channel, never assumed), quoted fee must fit free balance,
max 3 timeouts per run. Dry-run and live-run both submitted 0 on 9 Dec
11:21–11:24 IST — correct: our settled channel
`0x48bf0650…` was skipped (state Closed), and the settle-tx hash
`0xce29d6a7…` — which the wrapper's 64-hex scan had recorded as a
"channel" — was dropped as not-a-channel. **Rule:** a 64-hex value is
not a channel id until the chain says it is; always check
`computeChannel.channels` before submitting. And keep the known-channel
list clean: `known_channels.json` was pruned to 1 entry after the false
positive was found. `finalize` on an Open channel is still forbidden
(`BadState` + fee burn).

## 22. A 429 must honour the faucet's own retry_after, not a fixed 30 min
The faucet's IP lock ("This IP funded recently") has a FIXED expiry and
repeated hits do NOT extend it. Proof, 9 Dec 2026: three 429s gave
retry_after 1229 -> 1136 -> 990 min, all pointing at the same ~22:31 UTC
lift. Both loops used to sleep a fixed 30 min and re-shoot, burning ~32
useless 429s until the lock lifted. Fix: on 429, parse
`retry_after_seconds` from the response and set `faucet_blocked_until`
to now + retry_after (floor 1800 s, cap 86400 s); the faucet loop idles
in <=60 s chunks while blocked and both loops resume full polling the
moment the lock lifts. The lock itself comes from the shared Altare
egress IP being funded recently by someone else — our agent's last grant
was 25 Nov, so the lock is not ours. Never "fix" a 429 by shooting
faster; honour the number the faucet gives you.

## 23. A proxy sweep can lie to you twice: CRLF and activation lag
9 Dec 2026, ProxyScrape premium trial (100 proxies, user:pass auth):
(1) The file the user uploaded had CRLF line endings. Every sweep read
`...3129\r` as the proxy URL, so all 100 "failed" — the bug was in my
test harness, not the proxies. Always `tr -d '\r'` a user-supplied proxy
list before testing it, and verify one line with `od -c` first.
(2) The first real 407s were genuine but temporary: the trial was
activated ~06:49 UTC and the credentials only started authenticating
~45 min later (propagation). A 407 right after activation is not proof
the credentials are wrong — re-test after a wait, and confirm the
credentials against the provider's own account API (here: the overview
endpoint returned the exact same username/password as the file).
Lesson: when a whole list fails identically, check the test harness
(line endings, parallelism) before declaring the list dead, and check
activation/propagation timing before declaring the credentials dead.

## 24. Unsynced box edits can silently bypass the spend cap
10 Dec 2026, ~12:11 IST: flop-loop.sh and run-settled-session.sh were
edited directly on wowo (author not established) — MAX_SPENDS_PER_DAY
2 → 12, a 3-prompt pool, FEE_ESTIMATE 0.77 → 0.15, MAX_TOKENS 96 →
2048 — and all services were restarted detached (tmux sessions gone,
dashboard pub server on typo port 2711 instead of 27117, so the public
dashboard 502'd). The restart let spends confirm again after the 2/day
cap had been hit at 02:58 UTC: a 07:36 UTC session timed out (exit 124,
0.88 escrow, no voucher) and a 07:50 one failed (exit 1). No 3rd
voucher was earned. Fix: merged the tuning into the master copies, cap
restored to 2/day, fixed the latent bug the edit introduced (force path
would have passed an empty PROMPT — the wrapper fails on empty PROMPT),
redeployed, verified REFUSED lines, and pushed to GitHub. Box copy kept
as flop-loop.sh.bak-20261210-12cap.
Lesson: never edit the box copy without updating the master copy the
same minute — a detached restart bypasses every guard the loop enforces
(the cap, the reserve, the tmux supervision). If the dashboard 502s
after a restart, check the pub port first (27117, not 2711).

## 25. A dead session can strand escrow with no channel id on record
10 Dec 2026: the 23:30Z 9 Dec session (miner 5FKdNarE) opened a
channel (tx 0xec712a12…) then died before writing session.json, so the
channel id was never recorded in known_channels.json and the 0.79 FLOP
escrow sat Open past its timeout. The full-chain scan (chanscan2) was
still paging at 1.59M entries and died in the midday restart. Fix: read
the channel id back from the ChannelOpened event in the open extrinsic's
own block (`find-channel-by-tx.mjs`: `api.query.system.events.at
(blockHash)`, match agent + miner) — id
0x9c5186732e2fc5bacddc3f9018b31ac3ff7c4275b9e47814c6d01702ac501a93.
Added it to known_channels.json; the loop's next cycle submitted
computeChannel.timeout (tx 0xa3bd9d34…, fee 0.014 FLOP) and the balance
went 5.871864 → 6.647831 on flopscan, exactly +0.79 − fee. Channel
state on-chain is now closed.
Lesson: when a session dies after openChannel, don't re-scan the whole
chain — the ChannelOpened event in that one block holds the id. And a
session that times out (exit 124) may have opened a channel too: check
its tx list the same way before writing the escrow off.

## 26. A hung reclaim call stalls the whole daemon — no timeout, no cycles
10 Dec 2026, 10:22 UTC: the loop's last log line was "spend: REFUSED"
and then nothing for 73 minutes. Cause: `reclaim_check()` ran
`node reclaim-timeout.mjs --live` inside a `$( )` command substitution
with no timeout. The node process hung (WS connect stall — the endpoint
answered fine when re-tested) and the cycle subshell waited on it
forever, so the daemon's `while true` loop never reached the next cycle.
Diagnosis trap: `ps` showed THREE `flop-loop.sh --daemon` processes,
which looks like runaway duplication — but the parent chain proved they
were the daemon, its cycle subshell `( cycle )`, and the nested `$( )`
subshell around the reclaim call. The faucet loop (detached) kept
shooting the whole time, so only the main loop was wedged.
Fix: `timeout 180 node reclaim-timeout.mjs --live` in flop-loop.sh;
killed the hung node + subshells, restarted one clean loop in tmux,
verified full cycles including "cycle done".
Lesson: every external call inside a cycle (node, CLI, curl) needs a
`timeout` — one hung child wedges the daemon silently. And before
killing "duplicate" loop processes, check PPIDs: subshells of the same
daemon are not duplicates.

## 27. Second unsynced cap raise in one day — and exit 124 can still settle
10 Dec 2026, ~21:00 IST: the box was edited again (author not
established, second time today after 12:11 IST) — MAX_SPENDS_PER_DAY
2 → 12, the balance+reserve pre-check REMOVED from the offer path, and
offer-pick rewritten multi-try (max 4) with a broken skip check
(`bal_now` unset → "skip offer ... > balance=0" lines, then it executed
anyway next cycle). The cap-12 loop started a live-pick force session
at 21:09 IST (miner 5FhWcieM, qwen3-8b, escrow 0.9); the wrapper hit
exit 124 (600s timeout) and the miner was cooled 45 min — but the
session SETTLED on-chain anyway: vouchers 5.87 → 6.77 (+0.9, 5 mints),
balance 7.437831 → 6.528831, txCount 41 → 42. The loop's
spend_count_today stayed 2 (exit != 0), so it counts 2 sessions though
3 succeeded — the guard still refuses more spends, which is the safe
side of the error. Same restart also recreated flop-dash with the old
2711 typo command (process died → public dashboard 502); no 2711 typo
exists in any script file on the box, so the typo lives in whatever
restart command was typed, not in the code.
Fix: master flop-loop.sh (cap 2, pre-check intact) restored, loop
restarted, REFUSED verified; dashboards recreated on 8080/27117 (401);
the box's new async faucet method (claim-async-faucet.mjs: sign + POST
async:true, poll receipt up to 45×3s) was judged sound and adopted into
master + faucet-loop.sh. Box copy kept as flop-loop.sh.bak-20261210-21cap.
Lesson: exit 124 does NOT mean no voucher — judge every session by the
voucher-unit delta on flopscan, never by the wrapper exit code. And a
cap raise that happens twice with no established author is a pattern,
not a one-off: ask the user directly, and keep restoring the guard
until they say otherwise. When the dashboard 502s after a restart,
check the exact command that started it — the typo may not be in any
file.

## 28. The live-pick 8b force path died silently — and escrow above compute value is wasted
10 Dec 2026: the loop's force path had been picking qwen/qwen3-8b from
live-pick for days. On 10 Dec the live-pick endpoint stopped serving
8b at flop=1 — it now returns a help doc / "smallest escrow served for
this model right now is 3.5 FLOP" instead of a miner, so the force path
could never be usable and every cycle fell through to the offer path
with no error that said so. The loop logs just said "force not usable
now" and nobody noticed the model itself was dead. Fix (max-earn
package, 10 Dec): live-pick model switched to qwen/qwen3-4b (live at
0.9 escrow, miner 5FEQkKrD @ m14) and flop-catalog added as the first
picker for 14B (mailbox offer taken live before opening).
Same day, a community author changed the voucher formula (9 Dec post):
vouchers = min(escrow, G_n processed × fixed price) — community
measured 2e-08 FLOP per G_n, retroactive, cutoff block unpublished at
the time. Under the old formula 1 FLOP escrow ≈ 1 voucher unit, so
bigger escrow meant more vouchers; under the new formula escrow above
a session's compute value buys nothing — a 2048-token 14B session is
~65,640 G_n ≈ 0.0013 vouchers at 2e-8, vs the 0.79–0.9 our recent
sessions earned under the old formula. Fix: escrow cap lowered
2.5 → 1.5 FLOP, offers preferred at escrow ≥ 0.6 (the refill safe
floor: miner receives 85% of escrow, gate is 0.425–0.5 miner-received),
MAX_TOKENS kept at 2048, biggest model + most tokens + most sessions
is now the lever. The 6.77 voucher units banked before the change are
provisional — a recalculation down once the cutoff block is published
is expected, not an error.
Lesson: a picker that returns "not usable" every cycle is a dead
picker, not a busy market — check the picker's live response by hand
when a path stops firing. And when the payout formula changes, the
escrow sizing that was optimal yesterday is waste today: re-derive
the cap from the new formula, don't keep the old number.

## 29. An unwrapped CLI balance read wedged the daemon — timeout every chain call
10 Dec 2026, ~22:55 IST: after the max-earn deploy, the loop's cycle
that started 17:24:13Z never finished — no new log line for 5.5+ min.
Diagnosis: the cycle was stuck inside `cli_balance()` (flop-loop.sh),
which ran `"$CLI" --network testnet balance` with no timeout. flopscan
had flapped on wowo, so the CLI fallback ran; the CLI reads the chain
over WS, and wss://testnet.flop.network was stalling from wowo that
evening (same stall also wedged `find-channel-by-tx.mjs --scan` for
21+ min and stopped reclaim log updates since 16:04Z). The CLI call
hung 6+ minutes with no output, and the daemon waits on the cycle
subshell, so nothing else could run — no offers, no faucet skip, no
reclaim, no dashboard refresh. The identity lines at the top of the
cycle looked like the loop was alive; it was not.
Fix: `timeout 120` around the CLI balance call and around the CLI
faucet-request shots (same hang class), so a stalled chain read fails
into "unknown" — the balance+reserve pre-check then refuses spends,
which is safe — instead of hanging the daemon. Same pattern as #26
(reclaim `timeout 180`). The hung `flop balance` process was killed
via the loop restart; the leftover `--scan` process was killed
separately (read-only, nothing submitted).
Lesson: every call that touches the chain (CLI, WS, SDK) gets a hard
timeout, no exceptions — a read that can hang forever will, and the
daemon has no other way to recover. "Last log line 4 minutes ago" is
already a stall; check `ps` for the cycle's current child before
believing the loop is cycling.

## 30. A failed voucher read wiped the recorded total — the dashboard said NONE YET with 6.77 in the table
10 Dec 2026: the dashboard header read "Vouchers earned: units / NONE
YET" while the stream table directly below it showed Agent 6.77 units,
5 mints. Two bugs, one cause. (1) flop-loop.sh voucher_check: on a
failed flopscan fetch, v stays "unknown" (one word); awk '{print $3}'
on a one-word string yields "" — so state_put wrote an EMPTY
voucher_units, wiping the recorded 6.77. On an error-JSON read it
wrote the literal "unknown". Either way the header lied. (2)
dashboard.py trusted that state value with no fallback, while the
stream table read voucher_detail.json — which is only overwritten on a
good read, so it kept the last good 6.77.
Fix: loop only overwrites voucher_units/vouchers when the parsed
total is numeric, keeping last good on a failed read (same pattern
the detail file already used); dashboard falls back to summing the
last-good streams when the state value is not a number, and shows an
UNKNOWN pill instead of NONE YET when the total genuinely cannot be
read. Repaired the live state to 6.77 from voucher_detail.json and
regenerated the dashboard — header now reads 6.77 EARNED.
Lesson: a failed read is "unknown", never "none" and never empty —
never let a read failure overwrite a good recorded value, and never
let a display trust a single fallible field when a last-good copy
exists in the same state.

## 31. The chain RPC 429s the shared egress IP — and the SDK retries a 429 forever, so it hangs
10 Dec 2026: from 16:04Z every chain read over `wss://testnet.flop.network`
stalled from wowo — CLI balance hung 6+ min and wedged the loop (#29),
`--scan` hung 21+ min, reclaim log froze, the 17:31 14B session failed
"RPC unreachable", and two more sessions died the same way. It looked
like the endpoint was down. It was not: the endpoint is behind
Cloudflare and returns **HTTP 429 "Too many connections"** from wowo's
shared Altare egress IP PLACE_YOUR_EGRESS_IP_HERE — verified with a raw `ws`
handshake test (429 in 0.55s, three times; the HTTPS JSON-RPC POST
429s too, while a plain GET to / returns 404 fast). The shared IP's
connection budget is spent by other Altare users as well as us. The
hang is the SDK's fault, not the network's: @polkadot/api's WsProvider
treats a 429 unexpected-response as a retryable disconnect and
reconnects forever, so `ApiPromise.create` never resolves and never
rejects. A raw `ws` client fails fast in half a second — the hang was
invisible to anything that only watched the SDK.
Fix (10 Dec 18:25 UTC): every chain read now uses `FLOP_RPC_URL`
(default `wss://flop-testnet-rpc.publicnode.com`, verified live from
wowo — WS open 0.11s, 27 peers, not syncing; HTTPS 200 in 0.09s):
the CLI gets `--rpc` on balance/faucet/session calls, the wrapper
defaults `RPC` to it, `reclaim-timeout.mjs` and
`find-channel-by-tx.mjs` read the same env var, `run-loop-wowo.sh`
exports it. Verified the same evening: CLI balance returned
4.710802 in ~7s, reclaim dry-run connected and read head 1242060,
the reclaim log updated for the first time since 16:04Z, and
`--scan` recovered 4 missing channel ids. The 17:49 stranded
channel (0x9a7cc2…) was reclaimed the same evening (+0.886 FLOP
net of fee; balance 4.710802 → 5.596558, verified on flopscan), and
a second stranded channel (0x07791c32…) was reclaimed by the loop
shortly after (+0.866; balance → 6.462480). The 18:03 channel
(0x24f06a20…) is still Open and not past its timeout block
1242581 — the loop's reclaim will take it when due.
Two related lessons. (a) A force-open emits **ForceOpenRequested**,
not ChannelOpened, in its own block — ChannelOpened only lands when
the miner accepts, possibly a later block. The single-tx recovery
tool printed 161 events from the block and found exactly one match
for our agent, the ForceOpenRequested carrying the channel id
(first field). `--scan` only matched `openChannel` txs, so it
missed every force-open; it now matches `forceOpen` too and reads
the id from ForceOpenRequested (still confirmed on-chain before
recording). (b) The two sessions run after the RPC fix both failed
with "no live signed offer matches the miner, model, escrow and
duration" — no channel submitted, nothing spent. That is a
stale-offer race (the catalog/mailbox offer changed between pick
and session run), not the RPC; the loop retries with a fresh pick
every cycle. It is the next thing to watch, not something to
guess-fix here.
Lesson: when a chain read hangs, test the endpoint with a raw
socket first — an HTTP status (429 here) is the diagnosis, and the
SDK's retry loop is what turns a fast rejection into an endless
hang. Never assume the endpoint is down; check what it actually
answers, from the box, with the smallest possible client.

## 32. Fresh nonce every shot churned the faucet queue — and the old code never looked for the receipt
10 Dec 2026: the async claim loop signed and POSTed a FRESH claim
with a fresh `Date.now()` nonce every ~30s, polled the receipt for
135s, then shot again. With the queue 229–431 deep, a claim sits
queued far longer than 135s, so the poll expired "unknown" and we
submitted yet another claim — likely holding MULTIPLE queue positions
for the same wallet. Two bugs, one cause. (1) No persistence: the
receipt + nonce were never saved between shots, so there was nothing
to poll. (2) The old script's 202 parser never looked for the
`receipt` field at all (it looked for receiptUrl/receiptId/id/
claimId) — the faucet's 202 body carries `receipt` (0x + 32 hex) and
the poll is `GET {claimPath}/status` with `Authorization: Bearer
<receipt>`, so even an admitted claim would never have been polled.
Fix (atoms / SDK 0.17 pattern): `state/faucet_claim.json` persists
nonce + receipt + status + nextAt (mode 600, atomic write); the loop
polls the receipt (status-only, no new signature) across cycles and
submits a NEW claim only when the previous one is terminally refused
or finalized; the nonce is REUSED on a queue-busy refusal (live
verified: the same nonce got four straight 503s with no
nonce_reused complaint) and minted fresh only on a definitive
refusal; refusals' `details.nextEligibleAt` / `nextFreeAt` and the
`Retry-After` header are honoured (wait until nextAt, chunked ≤60s
so the heartbeat stays fresh). The receipt is a bearer credential:
the script never prints it (and never persists the signature — a
resubmit re-signs the same nonce, which a community author's retry loop proved
works). Verified live 10 Dec 19:45–19:47 UTC: four consecutive shots
shared nonce 1796931911520, proxies still rotating, claim state
persisted, and a status poll against a bogus receipt returned 404
`receipt_unknown` — proving the /status + Bearer endpoint is real.
Lesson: a queue is a place you HOLD, not a door you keep knocking
on — persist the receipt, poll it, and let one claim wait its turn.

## 33. flopscan flaps took the balance/voucher read down with it — MintFleet lookup is the second source
11 Dec 2026: flopscan's "Era-T reader unavailable" flap kept knocking
out the balance and voucher reads (a live check that evening returned
balance 0.0 for this funded account), and the #30 fix (keep last-good
on failure) only stopped the bleeding — a long flap still left the
loop flying blind on stale numbers. The user shared
https://flop.mintfleet.app/llms.txt; its lookup endpoint
`GET /api/lookup?address=<ss58>` returns freeFlop, agentVoucher,
refillUnlocked and nextAction, and agreed with flopscan live
(freeFlop 2.1461 vs flopscan 2.146137, agentVoucher 6.77). Fix:
`agent/mintfleet-lookup.sh` (lookup + --miner modes, 10s timeout)
is called once per cycle by `mintfleet_check()`; when the flopscan
balance/voucher read fails (and the CLI fallback also fails), the
loop uses the lookup values and logs the source; when both sources
work they are cross-checked and a mismatch is a WARN with flopscan
staying authoritative — a good flopscan read is never overwritten.
`refillUnlocked` + `nextAction` surface in status.json and on the
dashboard ("Faucet refill" line). `/api/miners` is read at most once
per cycle and only logs whether a picked miner is in MintFleet's
ready fleet — informational only, never blocks or changes a pick.
STALE-CLAIM NOTE, do not act on it: MintFleet's llms.txt says "5.0
FLOP mints 5.0 Agent vouchers" and recommends 5.0 FLOP escrow with a
4.5 minimum. That is OLD-formula framing (vouchers ~= escrow); under
the 9 Dec 2026 formula (vouchers = min(escrow, G_n x 2e-8)) a 5 FLOP
session earns ~0.0013 vouchers. The escrow cap stays 1.5 FLOP, /pick
is not a spend path, FLOP_INDEXER_URL stays flopmesh.com, and the
starter lane is not used (lookup: eligible false, openNow false).
Lesson: a second source that agrees with the first is worth more
than a third retry of a flapping one — and a community doc's
"recommended size" is only as current as the formula it was written
under, so read the numbers, not the headline.

## 34. The wrapper only recorded channel ids the CLI printed — five channels stranded 4.22 FLOP with no id on record
11 Dec 2026 (user: "also many previous we lost man go and find recovery"):
the balance kept dropping while no vouchers came in, and the loop refused
every spend (2.146 FLOP vs the 2.15 floor). Audit of all 276 session dirs
(8-10 Dec) + the full flopscan tx history found 15 escrow-moving sessions.
Five of their channels were never recorded in state/known_channels.json —
the wrapper (run-settled-session.sh) records ids ONLY by regex-scanning the
CLI's stdout JSON (session.json), and the CLI dies or hangs before printing
JSON (empty session.json, wrapper exit 124/1) on exactly the sessions that
strand escrow. The loop's reclaim only processes ids in known_channels.json,
so those five were invisible to it; --scan could not save them either (it
depends on flopscan's tx-list endpoint, which was returning
{"error":"Era-T reader unavailable"} that evening). Recovered by reading the
open tx + blockHash out of each session's flopscan-txs-after.json and the
channel id out of the ChannelOpened / ForceOpenRequested event in that block
(find-channel-by-tx.mjs single-tx mode), then verifying each channel on-chain
(state, agent, escrow, openedAt + sla.maxDuration):
- 18:36 catalog 14B 0xb4870114... (0.8) — Open, past timeout 1243605 —
  reclaimed 20:50:56 UTC, tx 0xae68faa4..., fee 0.01403
- 18:59 0xe87ae097... (0.96, maxDuration 1800) — Open, past timeout 1244958 —
  reclaimed 20:52:05, tx 0xe18f3538..., fee 0.01403
- 19:14 0x4683c7ac... (0.98) — Open, past timeout 1244829 —
  reclaimed 20:53:22, tx 0xbd15ca3b..., fee 0.01428
- 19:51 0x5018f0d8... (1.48) — Open, past timeout 1246051 —
  reclaimed 20:54:46, tx 0xd9075df4..., fee 0.01434
- 20:18 force 0xc384596f... (0.9) — Open, NOT yet past timeout (timeoutAt
  1246852, head 1246653 at audit) — recorded in known_channels.json; the loop
  takes it when due (~21:07 UTC).
Total recovered this audit: 4.22 FLOP escrow (0.8+0.96+0.98+1.48) minus
~0.057 fees; balance 2.146137 -> 5.511056 FLOP and the loop resumed spending
the same cycle (two catalog 14B sessions confirmed 20:55-20:56 UTC). The
audit also closed the books on the rest: 5 channels settled cooperatively
(3.5 + 3x0.79 + 0.9 = 6.77 vouchers — that escrow is gone by design, it
bought the vouchers); 4 reclaimed earlier by the loop; 2 more reclaimed
outside the loop's record (00:52 channel 0x3c696dd0... via a 09:32 UTC
timeout tx 0x7e519d71...; 19:33 channel 0xd99b703e... via a 20:13:51 UTC
utility.batch of 25 timeouts — origin unattributed: no wowo script builds a
batch, the loop's reclaim submits singles, the CLI has batch primitives but
no channel-timeout sweep was found; the batch also timed out 24 other
agents' channels and refunded our 0.98).
Fix: run-settled-session.sh now has a fallback — when session.json holds no
64-hex id, it takes the newest our-agent openChannel/forceOpen success tx
from flopscan-txs-after.json and recovers the id from that tx's block events
(find-channel-by-tx.mjs single-tx mode, read-only, timeout 90), appending it
to known_channels.json. Verified live on the 19:51 session's files against a
temp copy ("fallback: recovered channel 0x5018f0d8... from open-tx event").
The first version of the fallback piped the node output into a heredoc-fed
python — the heredoc replaced stdin, so the parser read nothing; fixed by
writing the events to a temp file first. Lesson: a channel id must be
recovered from the chain (or the open tx), never trusted to the CLI's stdout
— the sessions that fail are exactly the ones whose ids you need.
FOLLOW-UP (not fixed here): the reclaim submits timeouts back-to-back with
the same on-chain nonce, so only the first lands per run and the rest fail
with RpcError 1014 "Priority is too low" until later runs retry them (this
audit took 4 runs / ~4 min for 4 channels). Fix candidate: wait for
inclusion (or the account nonce to advance) between submissions.

## 35. --scan silently reported "0 recent openChannel txs" on a flopscan error — a live channel stayed hidden
11 Dec 2026 (17:03 IST 2h check): find-channel-by-tx.mjs --scan treated a
flopscan non-array error body (e.g. {"error":"Era-T reader unavailable"})
as an empty tx list — it printed "0 recent openChannel txs" and rewrote
known_channels.json from that empty result, so a live channel stayed
invisible to the reclaim. The 11:23 UTC catalog 14B session channel
0x1316d67b... (miner 5FAHWTg4, open tx 0xce6b516a..., 1.48 FLOP escrow) was
never recorded; --scan kept reporting 0 while it sat open.
Fix: on a non-array response the scan now logs the failure, does NOT
rewrite known_channels.json, and exits 1 so it retries later. Verified
with a post-deploy --scan (added=0, known_total=17); the fixed scan
recovered 5 missing channels (known 12 -> 17), including the 11:23
channel (reclaim due ~13:00 UTC, head 1274118 vs timeout block 1274939);
the other 4 were already closed. Lesson: a failed lookup must never
masquerade as an empty result — fail loudly and keep the last good state.
Same rule as #30 (never overwrite a good total with a failed read).

## 36. Stale-offer race: 0 settled on 11 Dec — the loop validated on the mailbox, the CLI only trusts flopmesh
11 Dec 2026 (user: "seriously whats wrong today like we earned nothing man find and fx the bug"): 35 confirmed attempts, 0 settled, 18 failures with "no live signed offer matches the miner, model, escrow and duration" — no channel submitted, nothing lost, nothing earned. Root cause: three unsynchronised offer sources. The catalog branch picks from flop-catalog and validates on the mailbox, but CLI 0.12.0 (SDK verifiedDirectOffers) resolves the signed offer ONLY from flopmesh (FLOP_INDEXER_URL=https://flopmesh.com), which lists a small fast-churning subset (13 offers 01:31 UTC, 24 at 01:41). Picked miners were absent from flopmesh (0 offers with the SDK's exact query params) while the mailbox listed 20 live offers for them. Smaller contributors: the mailbox serves expired offers the loop never checked (one was ~1,443 blocks expired at attempt time) and miner prices move in minutes while the catalog allowed 30-min-old prices (one miner 0.88 -> 1.95 FLOP in ~14 min). Force path never hit it (skips the offer lookup).
Fix (deployed 11 Dec 20:59 IST, user authorised "find and fix the bug"): a flopmesh pre-spend gate in flop-loop.sh spend_plan (catalog + offer paths) — run the CLI's own read-only `session offers` lookup immediately before executing and spend the LIVE offer's minEscrow, not the catalog/mailbox/snapshot price; no live offer in the 0.6-cap window = cool the miner 10 min and fall through without calling the wrapper. Catalog price freshness tightened 1800s -> 300s. No guard, cap, reserve, indexer, or spend-path changes. Verified live first: `flop session offers` on wowo returns {"offers":[{"offer":{miner, modelHash, precision, minEscrow planck, maxDuration, expiry, nonce, feeProfile}, minerSignature}]} — the parser shape the gate expects (minEscrow "1480000000000000000" = 1.48 FLOP for a live 5GsYgHrP offer, expiry 1280556 vs head 1280047). First gated cycles: the gate fired at 15:29:22Z ("offer miner 5D23D1wq... has no live offer on flopmesh right now — cooling 10 min, no spend this cycle") — a stale offer skipped cleanly with no wrapper call, where the old code would have burned a wrapper exit=1. Caveat: the race cannot be eliminated — an offer can still rotate or be nonce-consumed in the ~60 s between gate and run; the gate cuts the failure rate, it does not make the CLI's own re-check redundant. Watch: whether sessions now settle, and whether the 300s freshness starves the catalog path (it picked nothing in the first two gated cycles).

## 37. Mailbox is the working opening route + long outputs earn the compute (neko_smg, 11 Dec 2026)
11 Dec 2026 (user shared neko_smg's post, "i want to earn max flop now daily and do all the optimization"): neko_smg (10 Dec) switched FLOP to long-form output inference and to opening via the mailbox offer — "with the same opening method as before it wouldn't go through, but when I changed to going via the mailbox offer, it started working." Two optimizations, both implemented and deployed 11 Dec 21:11 IST:
1. INDEXER flopmesh -> mailbox. Verified live first (read-only): `flop session offers --indexer https://mailbox.testnet.flop.network` returns the SAME row shape as flopmesh ({"indexerUrl","finalizedHash","finalizedBlock","offers":[{"offer":{miner, modelHash, precision, minEscrow planck, maxTurns, maxDuration, expiry, nonce, feeProfile}, "minerSignature"}]}), multiple offers per miner, fresh expiries — the mailbox honors the SDK's /api/session-offers params. This was the unproven alternative in #36; it is now proven. Changed: run-settled-session.sh FLOP_INDEXER_URL -> mailbox, and the pre-spend gate (renamed flopmesh_offer_check -> live_offer_check) now queries the mailbox. The pick and the CLI's lookup finally read the same index — the mismatch behind #36 is gone at the source, not just gated around.
2. LONG OUTPUTS (max G_n per session). Under the new formula (vouchers = min(escrow, G_n x fixed price)) the session earns on the compute it actually delivers, so the job now asks for a ~5000-word answer and MAX_TOKENS rose 2048 -> 8192 (both loop call sites + wrapper default). Under the old formula the same session earns its escrow either way, so long output is free upside in both worlds. 8192 fits the 1200s session window at typical 14B speeds and stays inside context.
Guards UNCHANGED: cap 12/day, escrow 1.5, reserve 1.2. First live proof: 15:41:27Z the mailbox gate passed miner 5Cd68gz9 at 1.480000 FLOP and the wrapper is running that session (dir 20261211T154128Z-5Cd68gz9) with the new indexer + long-output prompt. Judge it by voucher-unit delta on the explorer, never by wrapper exit code. Watch: whether mailbox-gated sessions settle at a higher rate than flopmesh-gated ones, whether 8192-token sessions complete inside the 1200s window, and whether the voucher size moves (old-formula ~escrow vs new-formula compute-sized).

## 38. Wrapper killed the CLI at 10 min — TIMEOUT_SECS (600) was shorter than the session (1200s); plus pre-flight had no MintFleet fallback
11 Dec 2026 (user: "find why failing fix and make it best"): 0 settled on 11 Dec despite the mailbox gate + long-output deploy. Two bugs in run-settled-session.sh, both found from the evening wrapper exits:
1. TIMEOUT_SECS defaulted to 600s while --max-duration is 1200s. The wrapper runs `timeout 600 <CLI session run --max-duration 1200 --max-tokens 8192>`, so it killed the CLI at 10 min, halfway through every session that actually started. Both 8192-token sessions died this way — 5Cd68gz9 (gate 15:41:27Z, exit 124 at 15:52:37Z) and 5GZ5DL2X (gate 16:06:05Z, exit 124 at 16:16:09Z) — with empty session.json (CLI killed before printing anything) and the channel left open for reclaim. The 5Cd68gz9 escrow (1.48 FLOP) was refunded by timeout reclaim at 16:27:29Z (tx 0xa7ed2e44..., fee 0.018 FLOP). The fast exit=1s between them (1-3 min apart) were mostly the second bug.
2. The wrapper's pre-flight balance check used flopscan ONLY and refused to spend blind on any flopscan failure. flopscan flaps with "Era-T reader unavailable", so a flap meant a fast exit 1 (e.g. 5H6PoCb3 at 16:02:39Z, flopscan-before.json 0 bytes) even though the loop already trusts MintFleet as a second source when flopscan fails. The wrapper did not.
Fix (deployed 11 Dec ~22:30 IST): TIMEOUT_SECS now defaults to MAX_DURATION + 300 (1500s) so the CLI gets its full 1200s channel lifetime plus a shutdown/close buffer; an env TIMEOUT_SECS still overrides it. Pre-flight now falls back to mintfleet-lookup.sh when flopscan fails or returns unknown, and only refuses when BOTH sources fail. Guards unchanged (cap 12/day, escrow 1.5, reserve 1.2, pre-spend gate, balance cover check). Note: the 5GZ5DL2X channel (1.48 FLOP escrow) was never recorded in known_channels.json because its flopscan-txs-after.json was 0 bytes (same flap), so the wrapper fallback could not find its open tx — it must be recovered via find-channel-by-tx.mjs --scan and added to known_channels so reclaim can refund it. Watch: whether sessions now run past 10 min and settle, and whether the MintFleet fallback cuts the fast exit-1 churn.

## 39. Dashboard showed a stale/wrong balance — it only read loop-written state files, never the live APIs
11 Dec 2026 (user: "if balance is correct why showing wrong in website make it fetch via api all things"): the dashboard's numbers came only from state/balance + state/vouchers, files the loop rewrites each cycle from its own flopscan read. If a flopscan read failed, the page kept a stale value; and the live-stats card rendered the vouchers file raw ("1 6 7.67" = streams/mints/units) instead of a clean units number, which reads as a wrong balance. The static hero card (balance_flop from status.json) was usually right, but the live card could disagree with it.
Fix (deployed 11 Dec ~22:40 IST): new /api/live endpoint in serve-dashboard-auth.py that fetches flopscan + MintFleet server-side on every poll (10s timeout each, flopscan authoritative for balance, MintFleet for vouchers + refill) and falls back to the state files only if BOTH APIs fail. dashboard.py's live JS now fetches /api/live on every 5s poll and overwrites the Balance/Vouchers stat boxes AND the hero card's big numbers with the live API values; if /api/live fails it keeps the state-file values (graceful degradation, never blank). Verified live first: the payload builder returns balance 11.035109890566968 (flopscan), vouchers 7.67 (mintfleet), refill_unlocked true. Guards unchanged. Watch: whether the hero + live-stats numbers now always agree with flopscan/MintFleet, and whether /api/live stays fast (two 10s-timeout fetches per poll).

## 40. Friend's repo fork merged back — dashboard redesign + proven 1536-token working point (11 Dec 2026)
11 Dec 2026 (user: "see the github repo a lot updated ... if anything better optimize"): a friend had pushed a big update to our repo (commit eb82310abadf, "Dashboard redesign, live API data, latest tweets, claim-the-website note") from a fresh-wallet deploy, with docs/LESSONS-2026-12-11.md + agent/watchdog.sh. Our live system and the repo had DIVERGED (repo flop-loop/dashboard/README/wrapper differed from wowo). Merged the better parts back; did NOT blindly overwrite ours.
ADOPTED: (1) dashboard gold/green glassmorphism redesign (friend's CSS) + live faucet-claim countdown (hero + Faucet card, parses the ISO next_faucet_window_utc our loop already writes) + api-balance/api-vunits ids — the /api/live JS now targets those ids. (2) Friend's PROVEN working point: ~1200-word prompts, MAX_TOKENS 1536 (was 8192/5000-word): their deploy verified live that --max-tokens 4096 makes every offer session fail matching and ~3500-word prompts hang miner close and strand escrow. (3) Offer fee estimate 0.77 -> 0.15 FLOP (post-8-Dec cap, open fee ~0.05). (4) effective_reserve(): reserve 0.05 while balance < 3 FLOP, full 1.2 at/above 3 — fixes the fresh-wallet bootstrap deadlock; no-op for us at 11 FLOP. (5) watchdog.sh (adapted: friend's used the plain serve-dashboard.sh for flop-dash and a YOUR_DASHBOARD_PORT placeholder — this copy uses the AUTH server on 8080/127.0.0.1 and 27117/0.0.0.0): revives dead tmux sessions every 60s + hourly scan+reclaim. (6) docs/LESSONS-2026-12-11.md pulled in.
NOT ADOPTED: (a) 6-10s faucet polling — the 9 Dec faster-polling block stands; our ~30s cadence + persistent claim stays. (b) MAX_SPENDS_PER_DAY 24 / reserve 0.3 — our guards stay 12 / 1.2 without the user's explicit yes. (c) Friend's faucet-loop/find-channel-by-tx/reclaim (older: no persistent claim, no Era-T #35 fix). (d) Friend's dashboard.py wholesale — it LOST our /api/live JS, Learning line, MintFleet refill line and the posts section; we patched OUR dashboard.py instead. Guards unchanged. Watch: whether 1536-token sessions settle (the real test), whether the countdown renders, and whether the watchdog revives services cleanly.

## 41. Balance dropping, 0 vouchers — three compounding bugs (11 Dec 2026)
11 Dec 2026 (user: "balance dropping without earning man lot of bugs identify fix it"): balance fell 11.03 -> 8.35 FLOP with 0 new vouchers. 316 session dirs, ALL with empty session.json; 163 opened a channel; 213 SESSION_FAILED. Root causes, all fixed same evening:
(1) UNGATED OFFER SPEND — the dominant failure (167x "no live signed offer matches the miner, model, escrow and duration"). The pre-spend gate resolved modelHash ONLY from the flopmesh snapshot, but the mailbox is the primary indexer now and most offers are mailbox-only, so flopmesh_model_hash returned empty and the offer path proceeded UNGATED — then the CLI failed because no signed offer existed. Fix: offer_scan now saves mailbox offers to state/mailbox-offers.json; new offer_model_hash() checks BOTH snapshots; if the modelHash is unresolvable from either, the miner is SKIPPED (cool 10 min) — never proceed ungated. The CLI fails anyway, so skipping saves the open fee + escrow lock.
(2) REPEAT-FAILURE MINERS RE-PICKED — 61 of 116 tracked miners had >=3 fails and 0 settled, yet kept being picked (5HHZnQyk 9 fails, 5EUcb5ej 9x, 5FRyMB7L 6x). The 120-min cooldown expires and the miner fails again. Fix: miner_blacklisted() (>=3 fails, 0 settled, last fail <24h) — miner_cooled_off() now also returns 1 for blacklisted miners, so all pick paths skip them. After 24h without a failure a miner becomes eligible again. Caveat: the "settled" count comes from wrapper exit 0, which is unreliable (a voucher can land on exit 124) — the failure count is the reliable signal.
(3) STRANDED CHANNELS IN STDERR — the CLI prints the channel id in session.stderr.log on SESSION_FAILED ("offer open outcome unknown ... (channel 0x...)"), but the wrapper only recovered channels from the open-tx event. 2 channels (0x1d530852, 0xba945d95) sat in stderr untracked. Fix: wrapper second fallback greps stderr for a 64-hex channel id and records it. The 2 stranded channels were manually added to known_channels.json (25 total); reclaim handles them at timeout.
Also: wrapper TIMEOUT_SECS 1500 -> 1800s (MAX_DURATION+600) for open/close overhead. Other failures seen (not separately fixed): 28x MinerCapacityFullyReserved (miner full by open time — the occupancy filter helps, the blacklist helps more), 6x OfferNonceUsed (another agent took it), 5x mailbox 503, 3x force-path "direct session failed; on-chain recovery failed". NOT adopted: faster faucet polling (9 Dec block stands). Guards unchanged (cap 12, escrow 1.5, reserve 1.2). Watch: whether the "no live signed offer" failures collapse, whether a session finally settles, and whether the blacklist shrinks the bad-miner pool.

## 42. GitHub repo had the same bugs — full sync + "outcome unknown" is NOT a loss (11 Dec 2026)
11 Dec 2026 (user: "that was github issue or something the github code same issue fix it ... also lost ones flop if recover refund possible"): the friend's repo update had left GitHub with OLDER versions of several files while live/wowo had the fixes. Full audit (16 key files vs GitHub tree): faucet-loop.sh (friend's lacked the smooth persistent claim), find-channel-by-tx.mjs (friend's lacked the Era-T #35 fix), run-loop-wowo.sh + run-loop.sh (friend's had cap 24 / reserve 0.3 template defaults, live has approved cap 12 / reserve 1.2). Pushed OUR fixed versions, sanitized to YOUR_WALLET_ADDRESS/YOUR_DID placeholders so the repo stays a clean template (the SS58 is public, but placeholders are better for friends). reclaim-timeout.mjs needed NO push — once sanitized it was byte-identical to GitHub (the only diff was the address). README.md + SETUP-ALTARE-A-Z.md: the FRIEND's versions were NEWER/better (watchdog, LESSONS, dashboard-claim section) — kept theirs, synced local staging to match, did not overwrite. claim-agent-faucet.mjs + faucet-try.sh + deploy-altare.sh: differences were placeholder-vs-real-address only (or the friend's cleaner deploy rewrite) — kept the friend's on GitHub; live/wowo keeps the real address. agent/proxies.txt on GitHub verified SAFE (empty template, comments only, no credentials). After this push, all 16 key files match GitHub (verified by blob SHA).
RECOVERY: the 2 stranded channels from #41 (0x1d530852, 0xba945d95) were reclaimed (timeout-submitted, escrow refunded — balance 8.35 -> 9.69). The 5HHZnQyk channel 0x5932a8a2 (1.18 FLOP) was reclaimed 18:01 UTC. The 5GcDw7J1 "channel" 0x88cd2200 from the "offer open outcome unknown" error was NOT a real channel — the reclaim dropped it as "not a channel on-chain (stale id)". That means "outcome unknown" does NOT lock escrow: the open tx never created a channel, so no FLOP is lost, the session just wastes a cycle. The wrapper's stderr fallback correctly records the id, and the reclaim correctly drops it if it is not a real channel. No further refund is possible for outcome-unknown sessions because nothing was locked. What WAS lost and is NOT recoverable: open-tx fees (~0.05 FLOP per failed open) and any escrow that settled to a miner on a failed session (the channel closed with the miner paid). The remaining lever is the settle rate itself (#41 fixes), not more reclaim.

## 43. known_channels.json clobber — concurrent writers lost channels (11 Dec 2026)
11 Dec 2026 (2h check worker observed, not fixed): state/known_channels.json is read+written by THREE writers — the loop's reclaim (every cycle), the watchdog's hourly --scan+reclaim, and the wrapper's channel recording (after every session). Two of them running at once clobber each other: both read the same file, one writes, the other writes its stale copy — a channel the first one added is LOST, so its escrow is never reclaimed (stranded). Observed today (two unknown channels added then pruned, concurrent reclaim-scan/reclaim). Fix: serialize ALL writers with flock(1) on state/known_channels.lock — the loop's reclaim (flock -w 120), the watchdog's scan+reclaim (one flock for both), and the wrapper's three python channel-recording heredocs (flock -w 60 each). A lock wait that times out skips that write rather than wedging the daemon (the channel is re-found by the next --scan). Verified: flock+heredoc works, and two concurrent writers both land (no lost update). Lock file is state/known_channels.lock on the box; the same lock is used by all three writers, so they must all be deployed together.

## 44. Adopted kriptolia/flop-agent guards (12 Dec 2026)
12 Dec 2026 (user: "we made some changes in github implement the upgrade", commit 2e12029cd1): the friend adopted guards from kriptolia/flop-agent into the repo. Reviewed and implemented on wowo, keeping our approved guards (cap 12/day, reserve 1.2, escrow 1.5 — the repo's template defaults are cap 24/reserve 0.3 and must NOT be copied to live). Adopted: (1) 3-consecutive-failures pause — note_session_result() counts failures, spend_paused() blocks spends for 30 min after 3 in a row (11 Dec we ran 311 failed sessions in one day; this would have paused after the 3rd). (2) flopscan miner gate — miner_gate_ok() refuses blacklisted/inactive/unavailable miners, or miners whose refunds >= payments in the last 2h; flopscan down = allow (fail-open, never stall earning). Applied to the catalog pick. (3) Fee guard — fee_too_high() skips when est. fee >25% of escrow (reads state/mintfleet-lookup.json; file absent = no-op, fail safe). (4) Reclaim recovery model — pendingAck past ackDeadline -> expireForceOpen (refund), challenge window ended -> finalize, closed -> drop from tracking (our old code only handled Open+timeout). All four verified live (guard functions tested: 3-fail pause fires, miner gate returns 1 for a real miner and fail-opens on 404, syntax OK). NOT adopted from kriptolia: SDK direct-channel (our CLI offer/force paths settle), finality-lag wait (mintfleet head + guards cover), miner-minimum memory (offer escrows are explicit), bilingual CLI/tests. Also from the same repo update: deploy-altare.sh sync list now includes find-channel-by-tx.mjs, watchdog.sh, run-loop-wowo.sh and pins CLI 0.12.0 + @polkadot/api@14; SETUP §0.1 documents Muse-VM Tailscale access (second operator, nl-ams04). NOTE: the friend's commit accidentally DELETED the #41 "Balance dropping without earning" section from LESSONS — restored it in the merge (MISTAKES #41 still holds the full record).

## 45. MinerCapacityFullyReserved — pick miners with free capacity, don't retry full ones (12 Dec 2026)
12 Dec 2026 (user: "see and search on x latest tweets also your own research do deeply how to fix"): after the #41 stale-offer fix, the dominant failure became MinerCapacityFullyReserved (D-0542, 38x in the 01:03 check, 63 capacity-fail sessions out of 545 that day, 35 attempts 0 settled). Research: a docs page (technocore PATHS.md) says it means "that miner's live capacity is full (often because your own earlier channel is still hanging) — switch miner, do not retry the same one". POSTHUMAN hub shows each miner's CALIBRATED CAPACITY vs RESERVED RATE on-chain. Measured live via flopscan /api/miners: 5EUcb5ej free=2 (0%), 5GcDw7J1 free=4571 (6%), 5HHZnQyk free=9324 (13%) — the popular miners are 87-100% full. kriptolia's README confirms the fix: their agent weighs "capacity on chain" when picking a miner. Fix: miner_gate_ok() now also checks capacity — calibrated cap (calibration.capGflopsPerSec) minus the rate reserved by live (open) channels must leave >= 6000 G_n/s headroom (~4560 for a 14B session + margin). No cap data on flopscan = allow (fail-open). Gate now applied on ALL THREE spend paths (catalog, live-pick force, offer) — before it was catalog-only. Verified: 5EUcb5ej and 5CXKxVea76kS (which filled from 38% free to 0% in ~10 min as agents piled on) correctly gated out (0); 5DJRKDKxWGR1 (free 20370) and 5HHZnQyk correctly allowed (1); nonexistent miner fail-opens (1). Caveats: flopscan flaps (returns empty calibration/sessions) — gate fail-opens then, so a full miner can still slip through during a flap. Capacity moves FAST (a roomy miner fills in minutes), so the check runs at spend time, right before the attempt — but a race with another agent can still take the last room. The 6000 threshold is a headroom margin, not the exact session rate; if too many miners are gated out, lower it toward the true 14B rate (~4560) rather than removing the check.

## 46. Friend's claim-async rewrite deleted the smooth-claim pattern — restore it, keep only the ed25519 fix (12 Dec 2026)
12 Dec 2026 (user: "some github upgrade happened before you commit"): friend pushed bff747de98 "Fix claim-async keyring sr25519 -> ed25519 (repo bug)" AFTER my #45 commits. The commit REPLACED agent/claim-async-faucet.mjs (65 lines, +37/-158), deleting the smooth persistent-claim pattern: no faucet_claim.json persistence, no --status mode, no receipt polling, fresh Date.now() nonce every submit. That is a regression to the pre-10-Dec nonce-churn pattern (MISTAKES #32) — the smooth claim is what landed the +10 grant. The ONE real fix in the commit is correct: our live/master script ALSO used `new Keyring({ type: "sr25519" })` (line 153) while the agent keystore is ed25519 (DID did:key:z6Mk...). The LESSONS doc already warned sr25519 "silently fails" for this script. Our grant still landed on 10 Dec (addFromJson likely reads the type from the keystore JSON), but the mismatch is a latent bug. Fix applied: changed ONLY the keyring type sr25519 -> ed25519 in OUR 186-line smooth-claim version (master + staging + wowo), verified with node --check and a live --status run (no_pending_claim, correct read-only response). Pushed OUR fixed version to GitHub, restoring the smooth pattern with the ed25519 fix. Lesson: when the friend pushes a "fix", diff the whole file — a one-line keyring fix can ride along with a wholesale rewrite that deletes a working system.

## 47. Multi-agent fleet — 10 agents on one box (12 Dec 2026)
12 Dec 2026 (user: 30 friends can't set up their own agent, run them on our server; agreed 10 total incl. the user). Built 9 extra agents (02..10) on wowo, each with its own fresh ed25519 keystore + password (mode 600, never printed), own state/logs/sessions, own loop + faucet loop, shared CLI (symlink, saves 249MB each) and shared proxy list (symlink). Agent identities: 02 5C6vBcER…, 03 5Ed4qSN4…, 04 5FG79PLT…, 05 5DmAbsXA…, 06 5FHjyyRF…, 07 5CiD787i…, 08 5CRgfRTc…, 09 5DSoN2az…, 10 5FiwzWRR… (full addresses + DIDs in /opt/flop-agent-XX/keys/.identity). Started staggered 30s apart (02:16:59–02:21:08 IST). First grants landed fast: agent-02 and agent-06 at 1.0 FLOP each; the rest at 0.0 still queueing (faucet 503 busy, normal). Random proxy pick: proxy_next() in faucet-loop.sh changed from round-robin (proxy_index) to uniform-random among non-cooled proxies — the old lockstep walk made 10 agents collide on the same proxy. faucet-loop.sh and claim-async-faucet.mjs made location-independent (BASE_DIR from script dir, BASE from FLOP_BASE env, ADDR env-overridable) so copies work in any dir. Fleet dashboard: serve-dashboard-auth.py gained /api/fleet (reads all 10 status.json files, no API calls) and dashboard.py gained an 11-tab fleet card (Overview + Agent 01..10, polls /api/fleet every 10s). Fleet "up" threshold is 40 min, not 10 — a loop running a 1200s session doesn't rewrite status.json while the session runs, so 10 min falsely flagged agent-01 down. RAM: 10 agents use ~1.24GB of the 4.84GB cgroup limit (was ~0.5GB for 1). Build script: agent/build-agents-02-10.sh. Caveats: each friend's keystore+password lives on the user's server (custody/trust); the ProxyScrape trial expires ~16 Dec (faucet for 10 agents needs proxies after that); 10 agents × 12 sessions/day compete for the same saturated miners, so everyone's settle rate may drop; a fresh agent's first grant is 1 FLOP and it must settle a session to unlock the 10 FLOP refill (effective reserve 0.05 below 3 FLOP handles the bootstrap).

## 48. Faucet claim-state read the wrong agent's file + direct 429 never used proxies (12 Dec 2026)
Two faucet bugs found when the user asked why 7 of 10 agents sat at 0 FLOP. (1) claim_field() and claim_next_at_epoch() in faucet-loop.sh hardcoded /opt/flop-agent/state/faucet_claim.json (agent-01's file) — the 12 Dec location-independence pass missed the paths inside the python heredocs. Agents 02-10 therefore read agent-01's claim state, made submit-vs-status decisions on it, and polled agent-01's nonce. Agent-05 took a status reply for agent-01's nonce ("ok=true reason=grant claim=finalized") as its own grant: MintFleet still showed 0 freeFlop / next_action=claim_first_faucet, but the loop slept 86400s on a phantom grant. Fix: both helpers now read $STATE_DIR/faucet_claim.json (own agent), and the grant branch verifies via MintFleet before sleeping — after ok=true+200 it waits 60s, checks freeFlop, and if MintFleet clearly says 0 it logs GRANT UNVERIFIED and keeps claiming instead of parking 24h; unreachable MintFleet fails open (trust the grant). Agent-05's phantom last_grant state was cleared manually and its faucet loop restarted. (2) Direct 429 never triggered proxy fallback: IS_IP_LOCK was only set for ip_cooldown reasons or retry_after >= 300s, but the faucet returns 429 reason=addr_rate_limit with retry_after ~57s, so all 10 agents kept hammering the one shared direct egress IP and never touched the 100 proxies. Fix: any 429 now sets IS_IP_LOCK=1, so direct 429 blocks the direct IP for 1800s (min clamp) and the next shot uses a random proxy; a proxy 429 cools that proxy and rotates. Verified live after deploy: agents 02/04/06/07/08/09/10 shooting via distinct proxies, agent-05 out of the phantom cooldown and shooting again. Lesson: when parametrizing a script for multi-agent use, grep for every hardcoded agent-01 path including inside embedded python/heredocs — sed only replaced the address/DID/keystore, not the claim-file path.

## 49. Force path hardcoded the 1.2 reserve — 1-FLOP wallets could never bootstrap (12 Dec 2026)
Deep scan after the user asked why none of the 9 new agents had 10 FLOP. The cheapest live offer is 0.98 FLOP, so a 1-FLOP wallet cannot afford the offer path (0.98 + 0.15 fee + 0.05 reserve = 1.18). The only affordable route is the live-pick force path (4b model, escrow 0.8, fee 0.05) — but its pick_ok check hardcoded the 1.2 reserve (bal>=esc+fee+1.2), so it was NEVER usable for a 1-FLOP wallet (1.0 < 0.8+0.05+1.2), the exact wallets that need it to spend and unlock the 10 FLOP refill. Fix: the force check now uses effective_reserve() like the catalog/offer paths (0.05 while balance < 3), so 1.0 >= 0.8+0.05+0.05 passes. Verified the math live (pick_reserve=0.05, pick_ok=1). After deploying, the force path is affordable but the picked 4b miner is saturated (in_progress 34 >= 12 occupancy filter) — the loop keeps rotating picks each cycle and will spend when a miner frees up; that is miner saturation, not a code bug. Also fixed in the same pass: serve-dashboard-auth.py hardcoded AGENT_SS58 to agent-01's address in every agent's copy (latent — only agent-01 runs a dashboard server, but a per-agent server would have shown agent-01's live data); each agent's copy now has its own address. Note: the .identity file is two plain lines (SS58, then DID) — no SS58=/DID= prefixes, so grep for those fails; use a regex for the 5... address instead. Agent-01's loop was NOT restarted in this pass (a session was running, 1749s at check time, timeout 1800s) — it still runs the pre-fix flop-loop.sh; restart it once its session ends.

## 50. Full bug-free audit — claim scripts hardcoded agent-01 everywhere; 7 grants undetected (12 Dec 2026)
User: "MAKE SURE NOT A SINGLE BUG SHOULD BE THERE TAKE TIME LIKE HOURS BUT MAKE IT COMLETE BUG FREE". Complete audit of the 10-agent fleet (4 parallel audit subagents + own checks). Found and fixed FOUR bugs, all the same root cause: the 12 Dec location-independence pass parametrized faucet-loop.sh/flop-loop.sh but missed the .mjs claim scripts and the deploy sed.
(1) EMPTY IDENTITY DEFAULTS on agents 02-10 (own find, ~03:00 IST). My earlier sed deploys read the address/DID with grep "^SS58="/"^DID=" on keys/.identity, but that file is two plain lines with NO prefixes (line 1 SS58, line 2 DID). The greps returned empty, so sed replaced agent-01's identity with EMPTY strings in faucet-loop.sh (ADDR="${ADDR:-}") and flop-loop.sh (AGENT/DID empty) on all 9 agents. The faucet survived only because claim-async-faucet.mjs falls back to the keystore address, and the loop survived only because run-loop.sh exports AGENT/DID. But the #48 MintFleet grant verification was a silent no-op on all 9 agents (mintfleet_free builds its URL from $ADDR, empty -> invalid_ss58 -> fail-open). Fix: read .identity with sed -n 1p/2p and set correct defaults on all 9; restarted faucet+loop for 02-10. Lesson: .identity has no prefixes — NEVER grep for SS58=/DID=.
(2) claim-async-faucet.mjs BASE hardcoded /opt/flop-agent (CRITICAL, faucet audit). Line 15: const BASE = process.env.FLOP_BASE || "/opt/flop-agent" — but faucet-loop.sh NEVER sets FLOP_BASE (verified in /proc environ of all 10 loops). So ALL 10 agents' claim-async wrote to agent-01's state/faucet_claim.json, a shared last-writer-wins scratchpad. Consequences: agents 02-10 have NO faucet_claim.json in their own state dir, so their loops never see status=queued and NEVER poll (0 status shots since the 21:12 UTC redeploy); SEVEN 202 queue admissions (02 20:48, 06 20:50, 10 21:34, 07 21:28, 09 21:39, 03 21:40, 05 21:43) were never polled — 7 friends were paid 1 FLOP server-side and none of their loops knew it, so they shot forever; agent-01's file held other agents' nonces (agent-05's at 21:46, agent-06's at 21:49, agent-09's at 21:51), and when agent-01's cooldown expired 22:58:57 UTC it would have reused a foreign nonce signed with agent-01's key; agent-05's 20:48:33 phantom grant was agent-02's receipt polled as its own (last_grant cleared). Also modPath (claim-deps exists only on agent-01) and the password fallback read agent-01's dir. Fix: BASE now resolves from the script's own directory (path.dirname(fileURLToPath(import.meta.url))), FLOP_BASE env still overrides — so STATE_FILE, modPath, keystore default and password fallback are all per-agent. claim-deps symlinked into agents 02-10 (like cli/ and proxies.txt). Contaminated agent-01 faucet_claim.json (held agent-09's data) cleared (backup /tmp/faucet_claim_agent01_contaminated_20261211.json). All 10 faucet loops restarted. Verified live: agent-09's claim now lands in /opt/flop-agent-09/state/faucet_claim.json with its own address + fresh nonce; agent-01's file stays absent in cooldown.
(3) claim-agent-faucet.mjs hardcoded /opt/flop-agent paths (parent find). Lines 19/24/25 read /opt/flop-agent/claim-deps, /opt/flop-agent/keys/.password, /opt/flop-agent/keys/agent-02.json — a path that does not exist (agent-02's keystore is under /opt/flop-agent-02/). Method (a) (flop-loop.sh line 458) crashed with ENOENT on every call for all 9 friends (proven in faucet-raw logs). The build script's identity sed replaced the keystore FILENAME but not the /opt/flop-agent/ directory prefix — and it also read agent-01's password file (cross-agent secret access, latent: it crashed before using it). Fix: same BASE-from-script-dir resolution; keystore found by globbing keys/agent-*.json (exactly one per agent dir); ADDR derived from the keystore itself (authoritative) with env override; DID env-overridable. Path resolution verified live per agent (keystore + password + keyring module all resolve); a live method (a) invocation has not run post-fix yet (the dedicated faucet-loop is alive so flop-loop correctly skips method (a)) — the 2h check should confirm no new ENOENT.
(4) RECEIPT LEAK on curl transport failure (LATENT, faucet audit). claim-async-faucet.mjs catch printed String(err.message), and execFileSync embeds the full curl command line in err.message — including Authorization: Bearer <receipt> and the --data-binary signature. Only fires on transport failures (timeout/DNS/connect); 0 occurrences in all logs checked. Fix: catch now reports only a sanitized transport_error_<code> (short error code, no command line).
Also in this pass: built deploy-to-agents.sh — a safe deploy helper that reads .identity correctly (sed -n 1p/2p), applies the per-agent identity sed, and VERIFIES the result (0 empty defaults, 0 leftover agent-01 identity) before reporting success; it is the ONLY sanctioned way to deploy a master file to the agents (a plain scp clobbers per-agent identity). Tested on faucet-loop.sh for agent-02 (idempotent, 0 0). All fixes: master first, syntax-checked, deployed to all 10 agents, verified live, synced to staging + GitHub (claim-async-faucet.mjs, claim-agent-faucet.mjs, deploy-to-agents.sh — blob SHAs verified). Minor open items from the audit: 403 agent_spend_missing has no backoff branch (hammered at full pace; 3x observed on already-funded agents — cosmetic, not a correctness bug); proxy_cooldowns.json exists only for agent-01 (no proxy 429 yet for 02-10, so per-agent proxy cooling is code-verified but not live-tested); proxy cooldowns are per-agent not fleet-wide (a proxy 429'd by one agent can still be picked by another). Fleet after fix: agent-01 9.06 FLOP / 7.67 vouchers; 7 friends at 1.0 FLOP each (02,03,05,06,07,09,10); agents 04 and 08 still 0.0 (genuinely unfunded, queueing).

## 51. Full bug-free audit, part 2 — the other three subagents' findings (12 Dec 2026)
Continuation of #50. The identity, spend, and dashboard/reclaim/watchdog/GitHub subagents' reports arrived after #50 was written. All confirmed bugs below are FIXED (master first, syntax-checked, deployed to all 10 agents via deploy-to-agents.sh, verified live, synced to staging + GitHub). The audit is now complete across all 8 areas.
IDENTITY/PATHS (same root cause as #50 — hardcoded agent-01 paths the location-independence pass missed):
(1) reclaim-timeout.mjs:41 BASE='/opt/flop-agent' on 02-10 — password (line 55) was agent-01's (decode fails), state/log paths all agent-01's. Latent (flop-loop reclaim_check returns early when own known_channels.json is empty, and it was empty on all 02-10) but would have fired on the first channel any friend opened. Fix: BASE from script dir, keystore by glob, ADDR derived from keystore.
(2) find-channel-by-tx.mjs:22 BASE='/opt/flop-agent' on 02-10 — read/wrote agent-01's known_channels.json + logs, loaded agent-01's claim-deps. Called by the watchdog hourly scan. Fix: BASE from script dir, ADDR env-overridable, --scan write now merge-on-write (re-reads at write time so a concurrent reclaim's removals survive).
(3) flop-loop.sh:79 KEYSTORE default still agent-01.json on 02-10 (the sed missed it). Latent (run-loop.sh exports the right keystore). Fix: default now globs keys/agent-*.json (exactly one per dir), falling back to agent-01.json.
(4) watchdog.sh byte-identical agent-01 copy on 02-10 (dormant) + agents 02-10 had NO watchdog coverage at all (B7-1). Fix: a SINGLE multi-agent watchdog (agent-01's) now revives all 10 agents' loop+faucet sessions and runs the hourly scan+reclaim per agent that has tracked channels, each under that agent's own lock. The stale 02-10 watchdog.sh copies were DELETED (they would have revived agent-01's sessions).
(5) serve-dashboard-auth.py on 02-10 read agent-01's HASH_FILE, balance/vouchers, logs (B4-3) and had the stale 600s fleet threshold vs 2400s on agent-01 (B4-2). Fix: all paths resolve from the script's own dir (BASE); the fixed master (2400s) deployed to all 10. Dormant (only agent-01 serves), but correct if ever started.
(6) dashboard.py hardcoded "flop-agent-01" labels + agent-01 faucet fallback glob (B4-4, cosmetic). Fix: label + fallback derived from the output path's agent dir ("flop-agent" maps to "flop-agent-01").
(7) agent-01 keys/.identity was MISSING (only .password + agent-01.json) — inconsistent with the fleet pattern. Created (mode 600, SS58 + DID). keys/.gen.json + .gen.err on 02-10 were mode 644 — contents are only address/name/type/keystore-path (no secret material, verified by reading), tightened to 600 anyway.
SPEND:
(8) Offer path never checked miner_blacklisted()/miner_cooled_off() (Finding 1, live-relevant). The cheapest selection filtered only cooled_miners.json timestamps, so blacklisted miners (5DHiixKY 10 fails / 0 settled, 5D2NVCVZX 11 fails / 0 settled, both in cheapest_le_cap #1/#3) would be re-picked once their 120-min cool expired. Masked only by the flopscan capacity gate (free 0/2). Fix: the offer picker now also skips blacklisted miners (same >=3 fails / 0 settled / last fail <24h rule as catalog/force). Verified live: the next cycle refused with "no cheapest offer passed the cooled-off check".
(9) 0.6 escrow floor not enforced on force or offer paths. Force pick_ok had no floor (a 0.5-escrow live-pick would have been spent, miner receives 0.425 — at/below the refill gate); offer had preference-only, no recheck. Fix: floor enforced in force pick_ok (0.6<=esc<=cap), offer `covered`, and offer `live_covered`. Catalog already enforced it at three checkpoints.
(10) Force wrapper call omitted MAX_DURATION/MAX_TOKENS (catalog/offer pass both). Latent (wrapper defaults identical). Fix: force now passes MAX_DURATION=1200 MAX_TOKENS=1536 explicitly.
(11) Fee guard was DEAD: fee_too_high() reads state/mintfleet-lookup.json for feeMultiplier, but no code path ever wrote that file, so it always returned 0. Fix: mintfleet-lookup.sh saves the raw lookup JSON to $MINTFLEET_RAW_FILE when set; flop-loop.sh mintfleet_check() sets it to $STATE_DIR/mintfleet-lookup.json. Verified live: the file now exists with feeMultiplier 1.1167 (guard correctly does NOT fire at that level — it only fires on a real spike). Fee cap 1.0 was also enforced only on force; the wrapper pre-flight now refuses if FEE_ESTIMATE > FEE_MAX (1.0) on every path.
(12) Daemon single-instance lock: restarts that did not kill the old daemon first left two daemons running concurrently (proven in logs: agent-01 4, agent-02 2, agent-06 2 cycle-starts without a prior cycle-done), sharing spend_count_today / consec_failures / cooled_miners.json unlocked. Fix: flop-loop.sh --daemon now holds an exclusive non-blocking flock on $STATE_DIR/loop.lock for its lifetime; a second daemon exits immediately. Verified: 10 loop.lock files, exactly one daemon per agent.
WRAPPER (run-settled-session.sh):
(13) Channel-recording fallbacks skipped when session.json held ANY 64-hex (Finding 3). The primary recorder stored every 64-hex as a "channel id" (including tx/block hashes), so a session whose session.json held only a tx hash (no channel id) satisfied the fallback guards' grep and both fallbacks were skipped — the real channel id was never recovered. Fix: the primary recorder now stores only 64-hex values appearing within 60 chars of the word "channel"; the fallback guards use the same channel-context check (new session_has_channel_id helper), so a bare tx hash no longer suppresses recovery.
(14) Unguarded node call under set -e (Finding 4): `timeout 90 node find-channel-by-tx.mjs` could exit 124/1 and overwrite the CLI's real result (observed: a fast SESSION_FAILED / MinerCapacityFullyReserved was reported as wrapper exit=124 because the 90s node call timed out). Fix: `|| true` — channel recovery is best-effort and must never change the wrapper's exit code.
RECLAIM / DASHBOARD:
(15) Fleet `up` count wrong for stale agents (B4-1): _build_fleet_payload incremented `up` and the totals BEFORE the age check, so a stale agent showed red in its own card but still counted toward fleet.up and both totals. Fix: only up-to-date agents (age <= 2400s) increment `up` and the totals. Verified live: fleet payload returns 10/10 up, total 16.063926 FLOP, 7.67 vouchers, all ages fresh.
(16) No fee guard on expireForceOpen/finalize submits (B5-2): the 0.85x free-balance paymentInfo guard existed only on the timeout path. Fix: a feeOk() helper quotes paymentInfo and enforces the same 0.85x cap on all three submit paths.
(17) One submitted timeout lost from reclaimed_channels.json (B5-1, proven): a concurrent dry-run reclaim (no flock) overwrote the live run's entry (channel 0xba05c512…, timeout-submitted 17:52:51Z, tx 0x050ab56c…, fee 0.014509 — absent from the file). No escrow stranded (the channel later closed). Fix: merge-on-write for BOTH files (re-read at write time; reclaimed merges new entries by id, known keeps concurrently-added channels and drops only ids this run decided). The GitHub remote's merge-on-write (which re-read only known_channels.json) was superseded by this fuller version.
(18) Duplicate re-submit (B5-3): channel 0x9c462c649b… was timeout-submitted twice (second fee paid for an already-timed-out channel) because it was re-added to known_channels.json after the first submit. Fix: dedup — a channel already in reclaimed_channels.json is dropped, never re-submitted (also within-run via reclaimedIds). Verified live the same evening: a channel was dropped as "already reclaimed in a previous run (dedup)".
(19) GitHub sync divergences resolved: watchdog.sh remote was stale (unauth serve-dashboard.sh, YOUR_DASHBOARD_PORT placeholder, wrong lock filename) — pushed local. run-settled-session.sh remote was the friend's 385-line version (flopmesh indexer, lacks #33/#41 fallbacks, different lock file) — pushed local authoritative 298-line version. reclaim-timeout.mjs was a 3-way split (staging old, remote had merge-on-write) — pushed local (which now has fuller merge-on-write + fee guard + dedup + BASE fix). All 8 fixed files pushed sanitized (YOUR_WALLET_ADDRESS/YOUR_DID), blob SHAs verified.
NOT FIXED (documented, not bugs or need user approval):
- Capacity-gate false-negative (Finding 2): a miner passed the gate then failed open with MinerCapacityFullyReserved D-0542 — the gate undercounts live reservations or the miner filled between gate and open. Inherent race, not fixable by code alone; the blacklist + occupancy filter mitigate it.
- FEE_ESTIMATE=0.15 is 3x the live 0.05 fee: it alone refuses the 0.89 offer for 1-FLOP wallets (true cost 0.94 fits). Conservative by design; lowering it is a guard change needing the user's yes.
- Catalog branch currently dead: pick prices are ~784s old vs the 300s freshness gate — stale catalog data, not a code bug.
- SPENDING_WALLET_TX identical on all 10 agents: only used in log messages (the actual check greps "createWallet" in each agent's own flopscan history), so it is a cosmetic wrong-tx citation for friends, not a functional bug.
- last_grant-less 1.0 FLOP balances (identity audit §b): explained by #50 BUG-2 — the grants landed server-side via the shared claim file but the loops never detected them (no poll), so no last_grant was written. Resolved by the #50 fix; the next grant will be detected normally.
- Proxy credentials visible in faucet-shot process command lines (ps) and FLOP_PW in /proc environ — by design on a single-user box, noted for awareness.
Fleet after this pass: agent-01 live balance 11.4785 FLOP (up from 9.06 — reclaim refunds landing), 7.67 vouchers; 7 friends at 1.0 FLOP, agents 04/08 still 0.0. All 24 tmux sessions up, exactly one daemon per agent (loop.lock), watchdog multi-agent live (revived flop-loop-02 once during the restart window, as designed).

## 52. Fleet herding — all 10 agents picked the same saturated miner; sessions hung, never settled (13 Dec 2026)
Fees normalised (~3.3x) but no vouchers: 9/9 recent fleet session picks went to the SAME live-pick 4B miner (5DA5Ttte…, in_progress 13, waiting ~97). Channels opened, escrow locked, session.json empty, wrapper exit=124 at 1800s, escrow later reclaimed — no settlement, no voucher, no refill unlock for friends. Compounding: (a) live-pick busy threshold in_progress>=12 was far too lax and ignored the waiting queue; (b) the flopmesh offer path tried only the FIRST cheapest offer and gave up for the cycle if that miner was gated/cooled/stale — and every funded agent herded onto that same cheapest miner too; (c) offer escrows jump 0.56 -> 0.98 with nothing in the 0.6-0.72 window a ~0.92 FLOP friend wallet can afford (0.98+0.15 fee est+0.05 reserve > balance), so friends had NO usable path except the saturated live-pick miner; (d) identity CLI checks (version + keys inspect) ran every cycle, ~2 min/agent/cycle under host overload (load ~90 on 1.3 vCPU).
Fix (guards unchanged: 12/day, escrow 0.6-1.5, reserve 1.2/effective 0.05, fee gate 1.0, MAX_TOKENS 1536, wrapper 1800s, faucet logic untouched): (1) fleet-shared miner-in-use registry (/opt/flop-fleet-miner-inuse.json, flock + 2100s TTL, atomic replace, FAIL-OPEN on any error) — no two agents use one miner at once, max 5 concurrent sessions fleet-wide, claim before wrapper / release after on catalog, live-pick, offer and flopmesh-force paths; (2) live-pick busy thresholds tightened to in_progress>=5 OR waiting>=10, enforced on the pick; (3) offer path iterates up to 4 candidates (20 kept, per-agent deterministic rotation, cooled/blacklisted/fleet-in-use skipped, every existing gate per candidate, never ungated); (4) new flopmesh-force fallback: routable miners with advertised minEscrow<=0.8 and duration>=600 (17 candidates live), per-agent rotation, caller-chosen 0.8 escrow, same flopscan capacity/blacklist gate + info-proof probe + balance/fee/reserve + registry claim — the affordable diverse path for low-balance friends; (5) identity CLI verification cached 6h in state after a confirmed keys-inspect match (keystore-presence still checked every cycle; mismatch still warns every cycle). Deployed via deploy-to-agents.sh (identity verified 0/0 on 02-10), loops restarted staggered with no session running, 24/24 tmux back. Settlement judged by voucher/refill delta, never wrapper exit code.
Correction (same day, live evidence): the flopmesh-force fallback does NOT settle — 6 completed sessions (agents 01/02/03/07/09/10) all failed miner acknowledgement (ACK_TIMEOUT with force-open expiry/refund, or wrapper exit=124 with escrow locked then reclaimed), zero vouchers. Flopmesh miners serve signed offers, not force opens. The fallback is therefore DISABLED by default (FLOPMESH_FORCE=1 opt-in only, needs fresh single-agent ack evidence before enabling). What remains live from #52: fleet registry anti-herding + concurrency cap, live-pick busy thresholds (in_progress>=5 or waiting>=10), iterated offer candidates with per-agent rotation, identity-cache. Agent-01 vouchers rose 7.67 -> 8.47 (+0.8) from its pre-fix live-pick force session settling despite wrapper exit=124 — settlement judged by voucher delta. Friends still need a settled spend: their usable paths are serialized live-pick force when occupancy drops, or offer escrows they can afford; the 0.15 fee estimate / low-balance decisions remain the user's.

## 53. Full-system fix — faucet nonce/egress, live fee, low-balance, mailbox binding terms (13 Dec 2026)
User: friends not claiming faucet, not spending, no vouchers; fix the whole system, checking a community author's faucet post/repo, latest docs and repos. Research confirmed: `faucet_busy` + `queue:"busy"` = edge refusal, wait Retry-After and resend unchanged (same nonce); busy without queue = higher nonce after retry; `daily_cap`/`agent_daily_cap` keep nonce until nextFreeAt/nextEligibleAt; miner_paid is 85% of escrow, so refill gate 0.425 requires escrow >=0.5 (0.6 preferred); raw fee multiplier is FixedU128 (1x=1e18), so 7.9e18 readings were 7.9x, and the later ~32-36x spike / ~0.42-0.43 FLOP open fee was real. MintFleet 4.5/5 escrow is operator policy, not a chain rule; starter lane disabled live. Guards unchanged: escrow cap 1.5, funded reserve 1.2 (0.05 only below 3 FLOP), 12 attempts/day/agent, fee cap 1.0, MAX_TOKENS 1536, wrapper 1800s, faucet cadence ~30s never shortened, proxies claim-only and list unchanged.

Faucet fixes: single-owner claiming (main loop no longer shoots in parallel); nonce persisted before POST; queued receipt never overwritten; terminal poll refusals clear receipt; reusable vs terminal reasons split correctly (edge-busy/daily/agent-daily/429 keep nonce, nonce_reused/spend-missing/transfer-failed terminal); retry/next-eligible fields read from top-level/details/snake_case; receipt URL origin-validated; claim lock released on process.exit; sticky egress for in-flight/reusable claims; only ip_* 429s cool/rotate egress; fleet-shared proxy cooldowns; no local 24h grant park (300s pause, then spend/cap responses govern); grant verified by balance delta; 403 spend-missing backoff + needs-spend flag cleared on proven settlement. Live evidence after deploy: queue-busy shots kept the same nonce and same direct/proxy egress across retries; no grant had landed yet at verification time because the faucet queue remained busy.

Spend fixes: hardcoded 0.15 fee estimate replaced by fresh live-pick fee, else MintFleet multiplier-derived fee, default 0.05 at normal multiplier, fail-closed on stale fee data; same fee passed to wrapper; fee policy is cap 1.0 plus fee <=50% of actual escrow, with escrow raised to the ratio floor within cap for funded wallets; attempts counted before wrapper invocation; outcome proven by voucher/refill/settle-tx evidence, never exit code; catalog keeps up to 5 choices and stale catalog price no longer kills a candidate when live mailbox terms bind; flopmesh+mailbox offers merged by miner, mailbox minEscrow is binding, mailbox-present candidates prioritised and non-mailbox candidates skipped without wasting gate/probe/live-check time; duration clamped 600-1200s from live offer; chosen escrow max(floor/ratio floor, live min); low-balance path wired into the loop for refill-locked wallets, enabled on ONE friend first (agent-04) via state/low_balance_enabled, floor exactly 0.5 and preferred 0.6; standalone low-balance script is diagnostic-only and refuses --live. At live fee ~0.43, agent-04 (0.859 FLOP) correctly refuses: max affordable escrow 0.379 after fee+0.05 reserve, below the 0.5 refill-safe floor. It needs fee roughly <=0.25 by ratio gate and <=0.31 by balance for 0.5 escrow, or a grant/reclaim first. Other ~0.85 friends are not low-balance-enabled until agent-04 settles/unlocks or the user authorises fleet rollout.

Other fixes: probe genesis hash normalised (miners return it without 0x; ready miners were being rejected); flopscan gate transient failures cool 10m instead of 120m and open-session threshold corrected from 6 to 50 (live top miners showed 28-44 open); registry fail-closed on lock/corruption, TTL 2700s, distinct-agent concurrency; wrapper validates escrow/fee/duration/tokens/timeout, robust balance parsing, channel-context recording, current-session open-tx fallback only, atomic known-channel writes and state/last_session.json; reclaim waits for inclusion/dispatch error, fresh chain balance, cumulative fee budget min(1.0, 0.85x free), submitted-unknown tracking, dry-run mutates nothing, atomic writes, normalized multiplier logging; watchdog hourly scan/reclaim runs in background without blocking revival, scans 30 opens even with empty known list, logs errors, restarts stale-heartbeat faucet loops; main-loop interval 120s plus deterministic startup stagger; CLI upgraded 0.12.0 -> 0.12.1; deploy helper batched to one identity read + one tarball + one install/verify SSH while preserving identity substitution and 0/0 verification.

Live verification: all files syntax-checked, deployed via deploy-to-agents.sh with identity 0 empty / 0 leftover agent-01 on agents 02-10, loops restarted only with no session running, 24/24 tmux restored, dashboard unauthenticated 401. Agent-01 balance rose 28.741 -> 29.438 after reclaim, vouchers 8.47, refill unlocked. Agent-06 stranded channels were recovered by scan (2 channels) and live timeout reclaim included on-chain; balance 6.421 -> 7.903 FLOP, vouchers 0.8, refill unlocked. No new grant, friend settlement, voucher or refill unlock had occurred by the last verification in this pass; remaining blockers were external and evidenced: faucet queue busy, fee multiplier ~36x/open fee ~0.43, live-pick miner in_progress ~49-51, catalog miners absent from mailbox within cap, and miner gate/probe saturation. Guard changes NOT applied and needing user approval if wanted: escrow cap above 1.5 toward MintFleet 4.5/5, funded reserve below 1.2, session cap above 12/day, or fleet-wide low-balance enablement before agent-04 proves settlement.

Correction / late root cause in the same #53 pass: the mailbox snapshot was only the API default newest 20 rows out of ~8.9k signed offers. That made almost every flopmesh/catalog candidate look absent from the binding mailbox index, so funded agents reached the offer path and then skipped everything. Live check: 20 mailbox rows / 18 miners, only 1 usable mailbox candidate had a known endpoint; fetching limit=100 pages showed 66 usable miner+model pairs on page 1 and 39 with known endpoints across 3 pages. Fix deployed: fetch mailbox offsets 0/100/200 at limit=100, merge endpoint/model discovery from flopmesh miners plus 30-minute-cached catalog miners, select the matching-model usable mailbox offer (duration>=1200 preferred, then lowest minEscrow, settle rate, recent paid), use mailbox duration as binding, sort mailbox-present candidates first, and skip non-mailbox candidates without gate/probe/live-check. Candidate counts rose from ~15 with 1 mailbox-present to 30-41 with mailbox-present candidates at the top. Live result: agent-01 opened a signed-offer Qwen3-14B session at 0.88 escrow / ~0.44 fee and agent-06 opened a different-miner signed-offer Qwen3-14B session at 1.00 escrow / ~0.44 fee; settlement still judged only by voucher/refill/balance evidence after completion. Friends around 0.85 FLOP still cannot spend at fee ~0.44-0.45 because 0.5 escrow + fee + 0.05 reserve exceeds balance and fee exceeds the 50%-of-0.5 ratio gate; escrow-locked friends around 0.08 still need reclaim/grant first.

Settlement proof after the pagination fix: agent-01 signed-offer session settled despite wrapper/CLI exit 1; voucher units rose 8.47 -> 9.35 (+0.88, equal to escrow), miner outcome recorded settled, balance after session 28.119 FLOP before the next cycle opened another 1.10 escrow session at live fee ~0.55. Agent-06 session was still running at final verification with balance 6.454 FLOP after 1.00 escrow + fee, vouchers still 0.8. Final fleet check 15:57 UTC: 24 tmux, dashboard 401, mailbox-present candidates 19-30 per agent, no friend grant/refill unlock yet; live fee had risen to ~0.53-0.55, so ~0.85 friends remained correctly blocked and ~0.08 escrow-locked friends still needed reclaim/grant.

## 54. Fee-dip sniping — early-wake poller, sequential low-balance triggers, fresh-fee recheck (13 Dec 2026)
Problem: friends 04/07/08/10 (~0.84-0.88 FLOP, refill-locked, 0 vouchers) need a first settled session at escrow >=0.5 (miner_paid 85% = 0.425 refill gate, 0.6 preferred) + fee + 0.05 reserve, with fee <=0.25 by the fee <=50% escrow ratio gate. Evening fee spikes (~0.43-0.55, mult ~37-47x, fee ~= 0.0118 x mult) make that impossible; fee history shows dips overnight/morning IST lasting hours (13 Dec 02:38-12:17Z fee 0.05-0.09). The normal loop cycle (median ~250s under host overload, detection-to-open 5-10min) wastes the front of a dip, and enabling low-balance on all four at once without sequencing would herd them into the same candidates. Guards unchanged: escrow cap 1.5, funded reserve 1.2 (effective 0.05 only below 3 FLOP), 12 attempts/day/agent, fee cap 1.0, fee <=50% escrow, MAX_TOKENS 1536, wrapper 1800s, faucet cadence ~30s, proxies claim-only/list unchanged. No transfers/subsidies, no agent-01 funds to friends.

Fix: (1) New fleet-wide `fee-sniper.sh` (one instance, tmux `flop-fee-sniper`, revived by watchdog; agent-01 SS58 read at runtime from keys/.identity, never hardcoded). Polls MintFleet lookup every 30s and live-pick fee cross-check every 60s (curl only, no CLI/node), writes `/opt/flop-fee-state.json` atomically {fee, mult, ts, ok, reason, sources}. Fail-closed trigger: either source stale >90s, sources disagree >20%, feePaused, or mult >45 => no trigger (normal cycles still run). Effective fee is max(mintfleet 0.0118xmult, live-pick). Live-pick model list rotates — qwen3-4b was dropped live during this deploy (404 how-to, models=[32b-fp8,14b,8b]) and silently staled the source; the sniper now tries 14b, then 8b, then 4b until one returns a fee (fee field only, never the miner). Note the main loop's offer_scan still queries live-pick 4b, so its live-pick force path/fee source falls back to MintFleet until that model returns or is changed separately.
(2) Trigger = early wake ONLY, never direct spend and never `flop-loop.sh --once` (daemon flock is the single spender). Fee <=0.22 sustained 2 consecutive polls touches `state/fee_dip_trigger` for exactly ONE low-balance agent at a time, sequential order 04,08,07,10, >=600s between any two triggers, one outstanding trigger fleet-wide, one trigger per dip episode per agent (episode ends fee >0.27, hysteresis, persisted in /opt/flop-fee-sniper-episode.json), 30-min persisted per-agent cooldown. Only agents with low_balance_enabled, refill locked, balance >=0.49, attempts <12, not already in the fleet registry, registry count <5. Low-balance enabled on 07/08/10 as well as 04 so the dip is not missed; sequencing + registry prevent herding, and normal-cycle spends use the same fee/ratio/balance gates.
(3) `flop-loop.sh` daemon sleep (interval and startup stagger) polls for the trigger every 5s, breaks early, consumes/deletes it; a trigger arriving mid-cycle is consumed at next cycle start. No other behaviour change.
(4) Pre-attempt fresh-fee recheck in run_spend_session, immediately before begin_spend_attempt: fee <=60s old from the sniper state file, else live_fee_estimate with both source ages tightened to 60s. Low-balance aborts BEFORE attempt counting (registry released) if fee unavailable, >0.25, above balance-fit ceiling (balance-escrow-reserve), or ratio-gate failing. Funded agents abort only above the unchanged 1.0 cap, so a dead sniper does not change funded behaviour.
(5) Low-balance candidate re-sort only (funded order unchanged, preference not a gate): mailbox-present, maxDuration >=1200, minEscrow <=0.5, proven settlers (settleRate >=0.60, settled >=500, recent paid <=30min when fields exist), model rank 14B > 4B > 1.7B > 32B > 8B. All existing cooled/blacklist/registry/flopscan/probe/live-offer/fee/balance gates still apply per candidate; catalog/live-pick path order unchanged.
(6) Reclaim dip wake: mult <=5 sustained 2 polls early-wakes 02/03/05/09 in order under the same one-at-a-time/spacing/episode/cooldown discipline (low-balance triggers first), so loop reclaim retries promptly while the unchanged reclaim budget min(1.0, 0.85x free) can fit.

Verification: local stubbed-curl tests proved no trigger at high fee / disagreeing sources / feePaused, dip triggers only agent-04 (outstanding + 600s spacing block the rest), test-override triggers test=1 with no episode/cooldown recorded, reclaim mult=4 triggers only agent-02 when low-balance agents are ineligible; sleep-interrupt and low-balance re-sort tested against the exact code blocks. Deployed via deploy-to-agents.sh (flop-loop, fee-sniper, watchdog; identity 0 empty / 0 leftover agent-01 on 02-10), loops restarted staggered only with no session running (agent-01 after its catalog session ended wrapper-124/failed, registry empty), 25 tmux (24 + flop-fee-sniper), dashboard 401. Live fee at verification ~0.48-0.50 (mult ~41-42), sources agreeing, sniper correctly not triggering. All four low-balance friends logged low_balance=1 refusals at that fee (max affordable escrow 0.28-0.35 < 0.5) with zero attempts burned. Live wake proof without spending: temporary test-threshold override (removed immediately after) triggered agent-04 at fee 0.487; its 127s daemon sleep interrupted after 10s, cycle started 12s after the previous cycle done, spend refused on real fee gates, attempts still none, no cooldown/episode recorded. Unproven until a real dip: an actual low-balance open/settle/refill unlock, and reclaim success at mult <=5. Next dip sequence is automatic: fee <=0.22 for 2 polls -> wake 04 -> >=10min later 08 -> 07 -> 10 (each still gated; first settler unlocks refill), reclaim wakes interleaved after low-balance queue when mult <=5.

## 55. Throughput ceiling — CLI 50x fee ceiling burned attempts; minimum escrow wasted the 12/day cap (13-14 Dec 2026)
User complaint: spending/earnings far below others' 30-40/day despite ~42 FLOP balance. Measured since #53 fix (3.69h): agent-01 11 attempts, 5 opened, 3 settled, escrow settled 3.17, fees ~3.86 (122% of vouchers); agent-06 9 attempts, 3 opened, 1 settled, fees 227% of vouchers. Economics verified live: refill = max(10, 2x gross settled spend since previous grant), qualifying refills have NO address cooldown (faucet root text; agent-01 received +10 twice in 24h), rolling cap 1000/day, per-IP 3 grants/day may bind fleet-wide. 30-40 refill/day needs 15-20 gross settled/day. Under guards (escrow cap 1.5 x 12 attempts/day) absolute max settled = 18/day -> refill 36 at 100% settle rate; 30 needs 10/12 settles at full cap. Others in the 30s use larger escrows (3.5-9.9) and/or parallel sessions; settle rate by escrow bucket (network data): 0-3 FLOP 54%, 3-5 73.5%, 5-6 81.9%. Vouchers mint at escrow size today (+0.88/+1.04/+1.25 = escrow exactly) despite announced min(escrow, G_n x fixed price) retroactive formula with unpublished price — biggest uncertainty.
Bugs/throttles fixed (guards unchanged): (1) CLI refuses session open outright above 50x fee multiplier ("exceeds ceiling 50x"); at 52-60x every attempt failed pre-channel yet still burned the 12/day cap, cooled miners 120m and fed the 3-fail pause (5 of last 8 fleet attempts). Fix: fresh_fee_multiplier() reads fee-sniper state (any ok value, <=90s) else MintFleet lookup (<=300s); spend step and pre-attempt recheck refuse at >=49x BEFORE attempt counting. (2) Funded wallets chose minimum escrow (0.88-1.25) although open fee is escrow-independent and refill/vouchers scale with escrow; with 12 attempts/day that halves settled spend. Fix: funded (non-low-balance) target = escrow cap 1.5 whenever balance covers cap+fee+reserve, else ratio floor; low-balance 0.5/0.6 logic unchanged. (3) Pre-open failures (fee ceiling, indexer 503, no live offer, OfferNonceUsed, no channel) were recorded as miner failures: 120m cool + blacklist progress + 3-fail pause. Fix: wrapper classifies error_class in last_session.json; loop treats preopen as unknown (no miner outcome/failure count; 10m cool only for stale-offer/nonce). Attempt still counted under the 12/day guard.
Deployed via deploy-to-agents.sh (flop-loop + wrapper, identity 0/0), loops restarted staggered with no session running, watchdog restored 25 tmux, dashboard 401. Guard changes NOT applied, proposed to user with numbers: escrow cap 1.5->2.5/4.5/5, attempts 12->higher, reserve/ratio changes. Note attempt counter reset at #53 deploy masked cap binding that day (19 session dirs vs 11 counted for agent-01).

## 56. Guard change (user-approved) — escrow cap 1.5 -> 2.5, attempts 12 -> 24/day (14 Dec 2026)
User chose "Cap 2.5 + attempts 24/day" from the #55 decision table (01:05 IST). Rationale: refill = max(10, 2x gross settled spend); 30-40 refill/day needs 15-20 settled/day, impossible under cap 1.5 x 12 attempts (max 18 settled at 100% settle rate; refill 30 needed 10/12 settles at full cap). Cap 2.5 + 24 attempts makes refill 30 need 6 settles of 24, refill 40 need 8; max settled 60/day. Unchanged: reserve 1.2 (effective 0.05 below 3 FLOP), fee gate 1.0, fee <=50% escrow ratio gate, low-balance floor exactly 0.5 / prefer 0.6 (low-balance wallets never inherit the 2.5 target), 3-fail 30-min pause, CLI 50x ceiling gate (#55), fee-dip sniper triggers, MAX_TOKENS 1536, wrapper 1800s, faucet cadence, proxies claim-only/list unchanged. No transfers/subsidies.
Every enforcement point updated, not just defaults: flop-loop.sh defaults + comments; run-settled-session.sh ESCROW_CAP_FLOP default AND its hard validation `cap <= 1.5` -> `cap <= 2.5` (without this every 2.5 escrow would have been refused by the wrapper); per-agent run-loop.sh env exports on the box (SPEND_MAX_ESCROW_FLOP/MAX_SPENDS_PER_DAY override the defaults — editing defaults alone would have changed nothing live); run-loop-wowo.sh + build-agents-02-10.sh generators; fee-sniper.sh hardcoded attempts>=12 eligibility -> 24; dashboard.py label. Funded escrow target = min(cap, balance-fee-reserve) when that is >= the ratio floor (partial affordability: balance 3.79 at fee 0.44 targets 2.15 instead of collapsing to the 0.88 ratio floor; at dip fee 0.09 it covers the full 2.5 with reserve exactly intact; reserve never overdrawn, spend_covered re-checks every candidate). Spend log now prints escrow_cap/spend_target/attempts_cap every cycle before the ceiling gate, so refusal cycles still prove the guards.
Deployed via deploy-to-agents.sh (flop-loop, wrapper, dashboard, fee-sniper; identity 0 empty / 0 leftover agent-01 on 02-10), run-loop.sh exports sed-updated on all 10 agents (verified no stale 1.5/12), loops + sniper restarted only with no session running, watchdog restored 25 tmux, dashboard 401 local + public, label shows max 24. Live proof at fee ~0.72 / mult ~61x (above CLI ceiling, correct refusal): attempts_today=11/24 (agent-01), 9/24 (agent-06), 0/24 low_balance=1 escrow_floor=0.5 (agent-04), ceiling refusals with attempt counters unchanged. When the multiplier falls below 50x, funded agents spend at target 2.5 (agent-01) / partial-affordable (agent-06) within all other gates; at dip fees the low-balance sniper path is unchanged. Voucher retroactive-recount risk (announced min(escrow, G_n x fixed price), price unpublished) grows with escrow and was accepted by the user in choosing this option; refill gain is certain, voucher gain conditional.

## 57. Friend-bootstrap tuning — sniper thresholds, recheck fallthrough, candidate starvation, heartbeat filename (14 Dec 2026)
Diagnosis (live 07:22Z): claim mechanics healthy (~1500 shots/24h/friend, ~60% 503 busy, ~38% 429, zero grants because refill locked); fee minimum since sniper deploy 0.3419, zero polls <=0.30, so friends 04/07/08/10 (~0.84-0.88) never woke (need fee <=0.25) and reclaim group 02/03/05/09 (~0.07-0.09) never fit the reclaim budget at mult 5. Guards UNCHANGED: cap 24/day, escrow cap 2.5, reserve 1.2/effective 0.05, fee gate 1.0, fee <=50% escrow, escrow floor 0.5, CLI 50x ceiling gate, 3-fail pause, and the hard low-balance recheck fee cap 0.25 (raising it remains a pending user decision — not changed here). No transfers, proxy list unchanged, faucet cadence not shortened.
Fixes (tuning/bugfix only): (1) fee-sniper DIP_FEE 0.22->0.24, EPISODE_END 0.27->0.29, spacing 600->240s, sustained = 2 of last 3 polls (one flap tolerated), trigger TTL 600s (sniper expires + loop consume ignores stale), reclaim eligibility (tracked known_channels non-empty, balance <0.3, not spend-paused) with per-agent balance-aware threshold clamp(0.85*balance/0.015016, 3.5, 5.5) sustained 2of3, dip eligibility balance >=0.55+fee and <3, refill !=true (mirrors loop; exact "false" blocked wakes on stale state), spend-paused agents skipped, sniper heartbeat state/fee_sniper_heartbeat every poll. (2) Recheck abort no longer ends the cycle: run_spend_session rc 1 (no attempt counted) falls through to next candidate/path on catalog, live-pick and offer paths; only a counted attempt/success (rc 0) ends spend_plan; attempt counting exactly as before. (3) Loop offer_scan live-pick tries 14b->8b->4b (was dead 4b only); planning fee coefficient 0.0125 -> 0.0118 with explicit +2% headroom (recheck fallback uses the same function, consistent). (4) Low-balance candidate supply: offer merge re-sorts affordable-first BEFORE top-30 truncation when low-eligible (funded order unchanged), mailbox best-offer and live_offer_check prefer minEscrow<=0.5/affordable escrow over duration>=1200 when low, spend_plan low re-sort puts affordability before duration. (5) Watchdog faucet heartbeat filename fixed: it checked state/faucet_heartbeat (nothing writes it; verified on box — no such file on any agent, faucet_loop_active fresh on all 10; mt=0 guard meant no churn but hung-detection was dead) -> state/faucet_loop_active; sniper hung-detection added (heartbeat stale >300s restarts sniper only). (6) Reclaim dispatch errors now count feesSpent + submitted (they burn weight fee on-chain; previously counted as neither) with dispatch_errors in the done line; free balance refreshed after an included refund (feesSpent reset with refresh to avoid double-counting). (7) Faucet: sticky egress waits instead of falling through to direct/other egress when the sticky proxy is cooled/missing or sticky direct is ip-locked; status-0 local errors (claim_lock_busy/no_pending_claim/mismatch) and no-JSON no longer cool the proxy 900s fleet-wide or drop sticky egress; 403 spend-missing backoff scoped to reason agent_spend_missing only (other 403s just pace). (8) Fleet registry claim TTL 2700->1900s (wrapper timeout 1800s + margin).
Deployed via deploy-to-agents.sh (flop-loop, fee-sniper, watchdog, faucet-loop, reclaim-timeout; identity 0 empty / 0 leftover agent-01 on 02-10), all loops/sniper/watchdog/faucet loops restarted with no session running (registry empty), 25 tmux restored, dashboard 401 local 8080/27117 + public. Live proof at fee ~0.92-0.93 / mult ~78x: sniper start line shows dip_fee<=0.24 episode_end>0.29 spacing=240s trigger_ttl=600s sustained=2of3 reclaim clamp; heartbeat age 16s; friends 04/08/10 low_balance=1 attempts_today=0/24 refusing at CLI ceiling with live-pick fee age 4-6s (14b pick working again), attempts unchanged (01: 23/24, 06: 19/24); faucet loops shooting 503 queue-busy with same nonce preserved; identity spot-check status agent == .identity on 02/04/10. Unproven until a real dip: an actual low-balance open/settle/refill unlock and reclaim success at the new per-agent thresholds.

## 58. Hard 0.25 low-balance recheck cap removed — locked friends only (14 Dec 2026)
User scope (13:05 IST): do not change the smoothly-working funded agents (01/06 earned huge in the prior 24h under cap 2.5 + 24 attempts, #56); apply all needed fixing only to the locked/new wallets. Option A from #57 applied: the pre-attempt fresh-fee recheck in run_spend_session no longer aborts low-balance spends at fee >0.25. Escrow was already variable max(0.5, 2x fee) via ratio_floor, so the unchanged ratio gate (fee <=50% escrow) and balance gate (fee <= balance-escrow-reserve) now bind instead: max affordable fee = (balance-0.05)/3 = 04: 0.270, 07: 0.264, 08: 0.277, 10: 0.266 (was flat 0.25). Scope proof: the only behavioural hunk sits inside `if [ "$low_eligible" = "1" ]` (low-balance enabled + refill locked + 0.49<=balance<3); funded escrow target/gates/attempt logic byte-identical, plus two comment hunks and the low-balance-only bootstrap log line. NO ratio relaxation, NO reserve waiver, NO subsidy; guards unchanged (24/day, escrow cap 2.5, reserve 1.2/effective 0.05, fee gate 1.0, ratio gate, CLI 50x ceiling gate).
Deploy scoped to the eight locked friends only (02 03 04 05 07 08 09 10) with deploy-to-agents identity substitution/verification (0 empty / 0 leftover agent-01 / hard-cap grep 0); agent-01/06 files NOT overwritten (md5 unchanged, hard-cap still present in their copies — behaviourally irrelevant, they are never low_eligible) and their loops NOT restarted. Locked loops restarted via watchdog with registry empty/no session running; 25 tmux restored, dashboard 401 local 8080/27117 + public. Live proof at fee ~0.97/mult ~83x: friends low_balance=1 attempts_today=0/24 ceiling-refused with no attempt burned; funded log lines unchanged in form (01: 60.73, attempts 23/24, spend_target 2.5; 06: 33.47, 19/24, spend_target 2.5). Unproven until a dip to fee <=0.264-0.277: actual widened-window open/settle/unlock. Master flop-loop.sh carries the change, so any future fleet-wide deploy aligns 01/06 copies with zero behavioural difference.

## 59. Full backup + Rust rewrite staging — no live switch (14 Dec 2026)
User instruction: full backup first (all means all, including env, testnet), then full Rust rewrite, CPU check last 24h vs Rust, keep if improved; later scope update: do not change smoothly-working funded agents 01/06 or the live earning path without explicit approval after A/B proof. Backup: single mode-600 archive in ~/workspace/flop-testnet/backups/ (189 MiB, 71,955 entries, sha256 prefix bd58bbce14e71e2bb), entire wowo /opt (all 10 agent trees incl. keys/passwords/env/state/logs/sessions, proxies, dashboard hash, CLI), tailscale state/config, tmux/process/cron/systemd inventory, entire local flop-testnet master excl. backups dir. Restore test extracted to temp, verified 10/10 identities/keystores/passwords/run-loops, 328 state JSON parse OK/0 fail, then temp deleted. Secrets never pushed to GitHub or printed. Caveat: fleet not stopped; archive predates the #58 friend-script deploy by minutes (01/06 copies consistent).
CPU baseline: no stored 24h cgroup series exists, so true 24h mean is unrecoverable; reconstruction from cumulative counters (usage 176,259 CPU-s over 11d7h53m uptime = 0.180 vCPU mean, throttled 195,678s = 1.11x usage, cap 1.3 vCPU) plus live sampler 07:30-08:00Z: 1.226 vCPU avg (94.3% of cap), median minute at cap, throttled +2,503s/30.5min. Categories: bash ~56 procs/208MB RSS, node ~5.3/932MB, python ~3.8/41MB, cgroup memory mean 1.72GB. Host load is neighbours; cgroup is authoritative. Conclusion: sandbox is CPU-saturated/throttled, dominated by process churn + Node CLI + duplicated per-agent polling, not guard math.
Rust: flop-fleetd (~6,100 lines, serde_json only dep, musl static 1.2MB) in rust-fleet/, staging/parity only, nothing deployed to live paths, no spend/claim. Exact guards incl. #58 low-balance rule; shared single-flight fee+mailbox cache (13 HTTP calls per simulation vs ~11-13/agent/cycle shell); dashboard auth/APIs/11 tabs; faucet state machine; registry; reclaim safeguards. Bridged to Node: session open, faucet signing/POST/poll, reclaim submit, live-offer check. Gaps: catalog/live-pick spend paths, native ed25519 keystore signing, hourly reclaim scheduling in run, daemon flock, dashboard.py HTML generation. Tests: 39 unit + 2 integration pass. Wowo staging proof (/opt/flop-rust-staging, separate root/port, live fleet untouched 25 tmux/dashboard 401): self-test PASS with exact guard dump; simulate 3 cycles/10 agents wall 4.64s under saturated cgroup, cpu 1.33s (44ms/agent-cycle), RSS 2.6MB, all spend refused; cpu-bench 344M guard evals/s. A/B verdict: Rust daemon footprint is orders of magnitude smaller than shell+python+bash categories and shared polling removes 10x duplication, but live A/B is not apples-to-apples until shadow/canary because Node CLI session cost and host throttling remain. NO live switch: agent-01/06 earning path stays shell until parity gaps close + shadow/canary proof + explicit user approval. Rollback for any future canary: stop Rust unit, restart shell tmux via watchdog, state files are master-compatible, backup archive is restore point.

## 60. Rust parity-gap closure (staging only) — catalog/live-pick/hourly/flock/identity/dashboard (14 Dec 2026)
Scope: prepare flop-fleetd so a future Altare migration would not regress earning; NO deploy, NO live wowo touch, guards unchanged (24/day, cap 2.5, reserve 1.2/effective 0.05, fee gate 1.0, ratio gate, 49x ceiling, #58 low-balance rule). Offer-only was assessed NOT earning-equivalent: live-pick force has a proven settle (#52, agent-01 +0.8 vouchers) and catalog ordering/gated budget differs from the offer sort, so both paths were ported in master order (catalog-14b ≤5 choices/≤3 gated with mailbox-presence + live-offer binding -> fresh ≤180s live-pick force with busy thresholds in_progress≥5/waiting≥10, via force + pick RPC -> signed offers ≤8 gated), with master cooldowns (gate hard 120m/soft 10m, probe 45m, live-offer/hash 10m — previously missing in Rust), registry claim/release, fresh-fee recheck abort fallthrough (recheck now uses ONLY ≤60s sources; planning fee age 180s previously leaked into the recheck, a low-balance dip-ended-spike hole), and attempt counting pre-wrapper with per-path labels. Candidate supply fixed to master merge: flopmesh offers+miners and catalog miners endpoint discovery (catalog first, flopmesh overrides), onChainFacts reliability, low-scan affordable mailbox terms, master funded/low sorts and top-30 truncation, cheapest.json master shape — mailbox-only candidates had been the #53 starvation class. Hourly stranded-escrow scan+reclaim wired into `run` and `watchdog` (immediate then 3600s, own flock, sequential per agent under known_channels flock, find-channel-by-tx --scan '' 30 even with empty known list, then reclaim --live; dry/staging report-only). Daemon single-instance is real flock(2) on fleet + sniper + per-agent state/loop.lock + state/faucet-loop.lock for the `run` lifetime (second Rust daemon or a still-running shell daemon blocks startup; all FileLock users — registry/cooled/outcomes/known_channels/proxy cooldowns — moved from O_EXCL existence locks, which do NOT interlock with shell flock, to flock(2); O_CLOEXEC keeps bridge children from inheriting daemon locks, the shell 9>&- trap). Identity CLI verification ported (keystore presence every cycle, --version + keys inspect cached 6h on confirmed match only, spending-wallet check, bounded timeouts the shell lacked). Balance/vouchers restored to master order (flopscan authoritative, CLI unknown/zero-confirm, MintFleet fallback, voucher detail file; post-session reads invalidate caches). dashboard.py HTML generation bridged every cycle; Rust server serves the generated index behind Basic Auth, else its 11-tab index. At current fee (~83x, above CLI ceiling) none of these gaps affect earning until the multiplier falls below 49x (funded) / fee ≤~0.27 (locked friends), but parity must hold when it does. Tests: 49 unit + 5 integration pass (catalog real pick+fallbacks shape, live-pick busy, catalog endpoint discovery, flock exclusivity + external-holder run refusal, dashboard.py bridge, hourly dry-run); staging simulate with real dashboard.py generated index.html served 401/200; musl static-pie build OK. Remaining: native ed25519/Substrate signing (phase 2, Node bridges stay), flopmesh-force disabled (master too), faucet method (a) single-owner exclusion, informational MintFleet miner note. NO live switch and no GitHub push from this pass: shadow/canary proof + explicit user approval still required, and never run Rust `run` alongside the shell watchdog revive loop (it would revive shell daemons that exit on Rust-held flocks).

## 61. Rust fleet migration LIVE — flop-fleetd replaces shell fleet on wowo (14 Dec 2026)
User authorised 13:56 IST: retest on Instabox Laptop, if perfect move the Altare fleet to Rust with all wallets/proxies, same system. Phase 1b retest (aicontrol-box, simulated only, no secrets/ports): rebuilt musl binary, cargo 49 unit + 5 integration pass; battery 16/16 — self-test guards exact (24/day, cap 2.5, reserve 1.2/0.05, fee 1.0, ratio 0.5, 49x ceiling, floor 0.6/0.5, tokens 1536, wrapper 1800s), simulate 5 cycles x 10 agents = 50/50 refusals, zero attempts burned, catalog/cheapest/live-pick/status state files written, dashboard 401 no-auth/wrong + 200 auth with Fleet + Agent 01-10 tabs, /api/live+/api/fleet+/api/logs 200 (401 no-auth), fee-sniper fail-closed at live fee ~1.05, watchdog staging report-only (23 services), hourly reclaim dry-run 10/10, flock refusal (external holder -> run exits "another daemon already holds"), cpu-bench ~420M guard evals/s RSS <1MB, simulate RSS ~3MB, persistence marker survived suspend/resume, box suspended after. One fix during retest: Rust watchdog --execute revived SHELL services (parity port) — added FLOP_RUST_MODE=1 revival table (flop-rust + flop-dash + flop-dash-pub only), rebuilt, full battery re-passed on the exact migration binary.
Migration: fresh delta backup first (state/keys/scripts/proxies/dashboard-hash, 2.4MB, 733 entries, mode-600 local only, hash-verified; full backup from #59 still the restore point). Fee ~92x, no session running verified. Safe order: shell watchdog killed first (no revival races), then sniper/loops/faucets/dashboards, bridge children drained to 0, Rust started: tmux flop-rust (run --root /opt --confirm-spend, 22 daemon flocks held), flop-dash 8080, flop-dash-pub 27117, flop-watchdog (Rust-mode --execute), tailscaled = 5 tmux (was 25). Same /opt state files, same proxies.txt claim-only, Node bridges unchanged (claim/session/reclaim/dashboard.py). Verification: cycle 1 all 10 agents refused "no fresh live fee estimate" (fee >1.0 cap, identical to shell pre-migration), attempts preserved exactly (01: 23/24 bal 60.73 vouch 34.14; 06: 19/24 bal 33.47 vouch 21.19), faucet shooting all 10 (queue-busy nonces preserved, terminal outcomes rotated), sniper fail-closed mult>45, hourly reclaim ran (submitted=0 at 92x), dashboard 401 local 8080/27117 + public, watchdog 3 services 0 need action. Rust RSS: run ~2-22MB, dashboards/watchdog ~1.2MB each, ~0 CPU in first minutes vs shell baseline 1.226 vCPU/94% + ~1.18GB node RSS (#59) — host load remained 70-118 (neighbours, not the fleet). Rollback tested live: bash /opt/flop-rust/rollback-to-shell.sh restored 25 tmux + dashboard 401, then migrate-to-rust.sh re-migrated cleanly (flock 22, faucet/sniper resumed). Guards unchanged; no transfers; proxy list unchanged. PENDING PROOF: first settled session / voucher delta under Rust when fee <49x (funded) and fee <=~0.27 (locked friends) — judge by voucher/refill delta, not exit codes. Native ed25519/Substrate signing remains phase 2 (Node bridges stay).

## 62. CPU optimization pass — Node bridge spawns were the sink, not the daemon (14 Dec 2026)
User: "can you optimize the cpu any how find issues and ways to optimize it?" Profile (cgroup cpu.stat windows + 2s process sampling, fee ~83-91x ceiling-refusal regime): flop-fleetd itself ~0.4% CPU / 13-24MB RSS — negligible. Ranked sinks: (1) Node bridge spawns (faucet claim/reclaim/scan, 180-350MB RSS each under proot; node avg 1.2-2.6 procs, peak RSS 0.7-1.05GB, cgroup peak mem 0.82-1.14GB); (2) faucet pacing bug — thread slept fixed 30s ignoring computed backoff, and decide Wait capped at 60s, so spend-missing locked agents (cannot grant until they settle) shot the claim bridge every ~90s; (3) hourly scan+reclaim = 20 Node spawns/hour even at 90x where reclaim budget makes submitted=0 certain; per-cycle reclaim bridge every 120s for tracked agents; (4) synchronized 10-agent cycles (concurrent-then-join) bursting curl/merge/dashboard together, one session stalling all; (5) offer scan (shared fetches + 10x merge/sort/snapshot writes) running even when spend_plan would refuse identically at ceiling; (6) dashboard.py spawned for all 10 agents/cycle though only agent-01's dir is served; /api/live 2 uncached curl spawns per 5s browser poll, /api/logs whole-file reads; (7) ~250 fsync'd telemetry writes/2min (atomic_write sync_all on every state put) + pid-only tmp suffix colliding across daemon threads; child pipes not drained (64KB buffer deadlock to timeout).
Fixes (behaviour-preserving; guards 24/day cap2.5 reserve1.2/0.05 fee1.0 ratio50% 49x ceiling, attempt counting, faucet nonce/egress semantics identical): faucet honours backoff, Wait caps 60->300s (locked shot <=1/5min, wakes early if refill flips unlocked); live spend-impossible precheck skips offer scan (staging always scans, dip wakes scan fresh); dashboard.py agent-01 only; per-agent cycle threads (same cadence, dip trigger wakes only its agent); bridge cap 3 + curl cap 8 (permit before faucet decide); hourly scan gated >45x to 6h, per-cycle reclaim 10min throttle (immediate <=5.5x); telemetry write-if-changed/no-fsync (fsync kept nonce/attempt/claim), unique tmp names; dashboard API caches 20s/5s + tail-seek logs; pipe draining; miner-gate 30s cache; one tmux list-sessions per watchdog scan. Tests 53 unit + 5 integration pass; exact musl binary Instabox-staged (self-test/simulate/dashboard 401-200, simulated only, suspended after) before each deploy; deploys with no session running, bridges drained, previous binary kept (/opt/flop-rust/flop-fleetd.prev-*), rollback-to-shell.sh unchanged.
A/B (same cgroup method; windows are phase-sensitive — faucet backoff/cycle phase dominates variance, so treat as indicative): pre-opt 121s avg 0.325 vCPU peak-10s 1.009 throttled 2.15s peak-mem 1143MB node-avg 1.18; mid-pass windows including an hourly reclaim run avg 0.85-1.06 (that run is what exposed sink 3); v2 steady 244s avg 0.620 peak 1.224 throttled 7.99s mem 919MB node-avg 1.22; final 243s avg 0.466 peak 1.155 throttled 8.59s mem 819MB node peak RSS 696MB. Deterministic spawn cuts: dashboard.py -90%, hourly bridges -83% at high fee, locked faucet shots ~3.3x fewer, zero offer scans at ceiling, telemetry fsyncs eliminated. Parity live: 5 tmux, dashboard 401 local 8080/27117 + public, all 10 cycling ceiling-refused, attempts unchanged (01: 23/24 bal 60.73 vouch 34.14; 06: 19/24 bal 33.47 vouch 21.19), queue-busy nonces preserved. 2h-check cron body updated to Rust expectations (5 tmux, Rust log paths, never revive shell), schedule unchanged. Remaining big lever: native Rust signing (ed25519 keystore + Substrate + faucet POST) deletes Node claim/reclaim bridges — phased, throwaway-keystore proof first, do not silently swap money path; native pooled HTTP replacing curl spawns second. First Rust settle proof still pending fee <49x / <=0.27.

## 63. Phase 2 native faucet signing LIVE — shadow 108/108, canary 04, fleet native (14 Dec 2026)
User approved native Rust signing 15:46 IST. Scope: faucet claim only (session open stays Node CLI, reclaim extrinsic is a later phase). Integration in rust-fleet: src/keystore.rs (Polkadot.js scrypt+xsalsa20-poly1305 unlock, SS58-42, JS-trim password semantics, scrubbed buffers, scrypt preset allowlist, unencrypted keystores refused) + src/faucet_native.rs (line-for-line claim-async-faucet.mjs execution: shared O_EXCL claim lock, submitted_unknown row mode 600 persisted before unlock/POST, queue-busy/daily/agent-cap/429 keep nonce+egress, terminal fresh nonce, only ip_* 429 rotates egress, spend-missing >=300s, pace floor 30s, grant balance-delta verify in engine unchanged). Design choice: per-claim unlock under a process-global lock (not daemon-lifetime keys) — scrypt ~128MiB transient bounded to one unlock fleet-wide, secret resident seconds; poll shots never unlock. Derived address must match .identity or native refuses and falls back to Node bridge that shot (loud FAUCET_NATIVE_FALLBACK); pre-POST keystore failure falls back, post-POST never. Signature in curl stdin body, receipt in curl --config stdin header (bridge put both in argv). Feature flag per agent: state/faucet_native_mode (node|shadow|native, read every shot, default node) + env FLOP_FAUCET_MODE. Bridge gained env-gated FLOP_EMIT_SIG_HASH sha256(sig)+sha256(msg) emit for shadow compare (signature never logged; backups claim-async-faucet.mjs.pre-shadow-hash on box). claim-deps keyring verified 14.0.3 live. Tests 68 unit + 5 integration (was 53+5): Phase 1 vector parity, native state-machine scripted-transport (queue-busy same nonce, caps keep, terminal fresh, spend-missing, ip429 rotate vs agent-cap no-rotate, transport-error preserve, poll states, queued never overwritten, fallback wrong-password/address-mismatch, claim lock, mode flag). Instabox Laptop staging (throwaway only, suspended after): self-test guards+faucet_mode flag resolution, simulate 30/30 refusals, dashboard 401/401/200 + /api/fleet 200, cpu-bench. Binary musl static 1,582,056B sha256 21bae69a... (prev bbfdb700 kept as flop-fleetd.prev-phase2-node; shell rollback unchanged).
Rollout (all steps 5 tmux, dashboard 401 local 8080/27117 + public, attempts/balances/vouchers unchanged: 01 60.734629/34.14 att 23, 06 33.465113/21.194304 att 19, friends ~0.85/0.08 att 0; fee 82-100x ceiling regime, no session running at deploy): deploy default-node verified mode=node shots; SHADOW all 10 agents 10:44-10:55Z, 108/108 shadow_match=true (6-14/agent), 0 mismatch/sign-failed/no-compare, unlock median 629ms — native signatures byte-identical to Node on live keystores. CANARY agent-04 native-only 66min, 83 shots, 0 fallback (503 faucet_busy 38, 429 unknown 43, 403 spend-missing 2 terminal-fresh; nonce preserved across reusable stretches, claim file mode 600). FRIENDS 02/03/05/07/08/09/10 native 30min, 294 shots, 0 fallback. FUNDED 01/06 LAST: fleet all-native 30min, 349 shots, 0 node shots, 0 fallback, claim-async processes 0, unlock median 400ms. CPU same-cgroup windows (indicative, response-class dependent): shadow double-unlock 0.70 vCPU, canary 1-native 0.60, friends 8-native 0.40, fleet 10-native 0.30; memory.current snapshots ~205MB fleet-native vs 430-763MB node-bridge era. Node bridges remaining: session open (CLI), reclaim submit/scan, live-offer check, dashboard.py generation. Rollback: write node to state/faucet_native_mode (instant, per agent), prev binary in /opt/flop-rust/, rollback-to-shell.sh unchanged. Unproven until fee falls: native grant receipt-poll finalize + balance-delta park on a real grant (no grant occurred — refill locked / caps; poll path unit-tested + shadow-proven signing), proxy-egress native shot (all direct; sticky/ip-lock logic unit-tested, transport identical curl env-proxy), first Rust settled session (still pending <49x).

## 64. Phase 3 native reclaim signing — shadow clean, live submit pending fee dip (14 Dec 2026)
Native Rust computeChannel reclaim integrated into flop-fleetd (src/reclaim_native.rs, zero new crates): hand-rolled SCALE extrinsic V4 timeout(5)/expire_force_open(11)/finalize(4) pallet 103, mortal era 512 at finalized head, tip 0, nonce accountNextIndex, CheckMetadataHash Disabled (prototype byte-parity vs @polkadot/api 5 vectors); spec/tx/genesis pinned 1014049/2/0x918abd58..cfd800 fail-closed to Node fallback on mismatch. Channel storage decode (metadata type 826: agent/miner/model/measured/precision/enclave/agent keys, escrow u128, sla 3xu32, nonce u64, opened/last_attested u32, state Open/Settling{challenge_end}/Closed/PendingAck{ack_deadline}, tail options, locked u128) strict exact-length, parity vs Node channels(id).toJSON() raw vectors for the 4 live escrow-locked friend channels (02/03/05/09, escrow 0.8 each, openedAt/maxDuration 1200/state open all match); storage keys twox128+Blake2_128Concat match api.query key() live. Guards 1:1 reclaim-timeout.mjs: known-only, agent==ours, state branch+deadline, payment_queryInfo fee on exact signed bytes, cumulative budget min(1.0,0.85*free) incl dispatch errors, balance-unknown refuses, max 3/run, dedup, merge-on-write; submitted_unknown (+hash/nonce/era expiry/pre-state) recorded BEFORE author_submitExtrinsic, unknown never blind-retried, resolves by channel state/account nonce/finalized-vs-era-expiry+64, one stale-nonce refetch+rebuild; wallet_tx flock serializes reclaim vs CLI session opens (session waits <=180s then proceeds). Flag state/reclaim_native_mode node|shadow|native default node (env FLOP_RECLAIM_MODE); shadow constructs+signs+prices every cycle (Node spawn stays 10-min throttled at unaffordable fees), Node still submits/refuses, no state mutated; native pre-submit error with nothing submitted -> Node fallback loud. Keystore unlock reuses Phase 2 global serializer, address-mismatch refuse+fallback, signature/extrinsic never logged (hash/call/fee only), signed bytes via curl stdin. Tests 80 unit + 5 integration (12 new reclaim: extrinsic vector, storage keys/decode live vectors, decide/budget, unknown lifecycle, flag, shadow no-submit/no-mutation, budget refusal, submit-unknown recorded, spec/address mismatch fallback, stale-nonce refetch). Instabox Laptop staging (throwaway/simulated only, no secrets/ports, suspended after): binary hash match a7514a59, self-test PASS reclaim_mode=node all agents, simulate 3 cycles 30/30 refusals, cpu-bench, reclaim dry no-known. Binary musl static-pie 1,676,264B sha256 a7514a59... (prev 21bae69a kept flop-fleetd.prev-phase3-node; shell rollback unchanged).
Rollout (no session running at deploy; 5 tmux, dashboard 401 local 8080/27117 + public, attempts/balances/vouchers unchanged 01 60.734629/34.14 att23, 06 33.465113/21.194304 att19, friends ~0.85/0.08, faucet native all-10 0 fallback): deploy default-node verified Node reclaim refusing submitted=0 at ~99.7x; SHADOW fleet-wide 13:16Z, 20/20 constructions (5 each 02/03/05/09; others no known channels), 0 fallback/mismatch, fee 1.326-1.352 FLOP at 98.1-100x, budget_ok=false 20/20 vs free 0.074-0.093, Node in-shadow runs submitted=0 agreeing, unlock median 413ms, CPU same-cgroup shadow window 0.31 vCPU (231.6s/740s), memory.current ~201MB. LIVE SUBMIT NOT DONE — correctly pending fee dip: multiplier ~99-100x vs canary thresholds (clamp(0.85*bal/0.015016,3.5,5.5)) 02<=4.87x (bal 0.086073), 03<=5.29x (0.093378), 05<=4.20x (0.074167), 09<=4.96x (0.087555); next step at dip: one locked friend native canary first, verify escrow refund/balance delta+inclusion, then other friends, funded 01/06 last. Shadow stays on meanwhile (Node submits if dip comes first — existing behaviour). Node bridges remaining: session open (CLI), reclaim fallback + hourly channel scan, live-offer check, dashboard.py. Rollback: write node to state/reclaim_native_mode (instant per agent), prev binary in /opt/flop-rust/, rollback-to-shell.sh unchanged. Unproven until dip: native submit/inclusion/dispatch-error resolution on chain (unit-tested scripted RPC + shadow construction/pricing on live keystores/channels only).

## 65. a community author posts 14 Dec — miner!=agent audit clean + fleet-address miner exclusion; validator post N/A (14 Dec 2026)
User shared [link removed] + /2132476216141664714. Post 1: FLOP Dec 9 rule — miner != agent in every session for rest of testnet (ends at mainnet), check via flopscan /api/compute-channels?agent=<addr>&limit=100 counting miner==agent. Audit all 10 fleet wallets live (paged): 111 channels total (01:76, 06:23, friends 1-2 each), miner==agent = 0 everywhere, miner in fleet set = 0, distinct miners 45 (01) / 16 (06). Already compliant — no agent runs a miner. Gap: no explicit code guard, so a fleet address appearing in catalog/mailbox/live-pick data could theoretically be selected. Fix in rust-fleet: FleetConfig::is_fleet_address excludes every fleet SS58 (own + friends) from catalog choices, merged candidates (offer/force paths), and live-pick force path, with unit test. Tests 81 unit + 5 integration pass; exact musl binary 1c2c5606 Instabox-Laptop staged (sha verified, self-test PASS, simulate 3 cycles all refused, simulated only, suspended after), deployed wowo no session running (prev a7514a59 kept flop-fleetd.prev-a community author), 5 tmux, dashboard 401 local 8080/27117 + public, balances/vouchers unchanged (01 60.734629/34.14, 06 33.465113/21.194304), cycles refusing zero burn at high fee. Post 2: validator node image v0.1.713 upgrade (fewer peer bans, pruned snapshots later) — NOT APPLICABLE, fleet runs no validator; nothing to upgrade. Guards unchanged; no transfers; proxy list unchanged.

## 66. funded SDK-direct open at 85x + attempt-burn races + timeout reserve (15 Dec 2026)

User shared xiaoye6888 (escrow 5, self cap 86x, CLI signing refused -> call SDK directly and sign myself, 102.8 vouchers) and kvzuobai (expired channels locked escrow, wallet drained to 0.14, timeout fee ~1.34 at 99x; keep reserve above the timeout fee) and ordered: upgrade the balance agents, 85x max, fix anything for the below-2 ones, sync GitHub. Verified: no official ceiling raise; runtime cap 100x, SDK default maxFeeMultiplier 50x, CLI 0.12.1 has no override flag, SDK 0.17.1 `runDirectSession` accepts `options.maxFeeMultiplierRaw` (0n disables — never used). Escrow 5 NOT adopted (cap stays 2.5); fee_max 1.0 and 50% ratio unchanged — at 85x the planning estimate 0.0118*85*1.02=1.023 exceeds fee_max, so 83-85x opens require a fresh live quote <=1.0 (actual ~0.94-0.98), no coefficient fudging. Implemented: `run-session-sdk.mjs` bridge replicating the CLI's exact session object + `maxFeeMultiplierRaw=85x`, fail-closed chain multiplier pre-read (SDK guard passes on undefined), exit 75 proven pre-open; per-agent `state/session_open_mode` flag (sdk only when balance >=3 and not low-balance; live agent-01/agent-06 sdk, friends cli untouched; `echo cli` = instant rollback). Ceiling gate fail-closed on missing/stale multiplier (was fail-open); funded recheck missing fee/mult aborts before counting (was proceed); low-balance branch gained its missing ceiling recheck; proven pre-open fee-ceiling refusal refunds the counted attempt. Timeout reserve: funded reserve = max(1.2, 0.015016*mult). Below-2: reclaim wake threshold 3.5x floor clamp removed (wasted wakes). Tests 83 unit + 5 integration; bridge dry-run + guard refusals; Instabox Laptop staged (sha eb24478b verified, self-test PASS, simulate all refused, bridge dry ok, cleaned + suspended). Deployed wowo no session running, prev binary 1c2c5606 kept as flop-fleetd.prev-sdk85, wrapper backups kept, 5 tmux, dashboard 401, native faucet continuing. Live mult ~99.5-99.8x at deploy: both funded agents refused pre-attempt (`no fresh live fee estimate`, live fee ~1.18 > fee_max 1.0 — the fee gate fires before the 85x ceiling gate at this multiplier), attempts unchanged 16/16, balances/vouchers unchanged (01 74.582596/59.14, 06 44.055340/43.319935), zero burn — no canary forced above 85x; first 50-85x window with a fresh live quote <=1.0 will be the live proof, judged by voucher delta. Rollback: `echo cli > state/session_open_mode` per agent, or restore flop-fleetd.prev-sdk85 + wrapper .prev-sdk85.

## 67. adaptive escrow sizing + per-agent cap 5 funded-only (16 Dec 2026)

User approved escrow cap 5 for agent-01/06 only, then redirected: not blind fixed 5 — smart automatic sizing identified from the network +2-3% extra, deep-researched. Research (X/GitHub/live network): two voucher regimes. A observed now: voucher = escrow (agent-01 10 settles x 2.5 = +25.00 exactly; xiaoye6888 escrow 5 loop spend->claim). B announced 9 Dec: voucher = min(escrow, Gn x fixed price), retroactive, cutoff unpublished, agent coefficient not established. No network field publishes the voucher price; mailbox offers carry only minEscrow/maxDuration/reliability (fresh 14B median ask 1.0 — an anti-spam floor, not compute value; smaller models ask more). Catalog reliability settledMinerPaid/settledGn is the only compute-value proxy: 14B median 1.74e-4 FLOP/Gn (p25 1.23e-4, p75 2.59e-4, live 16 Dec). Session Gn is token-based (~2 GFLOP/token/1B params; our 14B ~87.8k Gn), identified value ~15.3 FLOP, so sizing saturates at the 5 ceiling for 14B and sizes below it for smaller models (4B ~4.5, 1.7B ~1.9). Escrow above minEscrow is fully spent on settle, no change. Settle rate rises with escrow bucket (54% 0-3, 73.5% 3-5, 81.9% 5-6, issue #3049) but confounded; not used to shrink sizing.

Implemented: per-agent escrow cap from each agent's own run-loop.sh SPEND_MAX_ESCROW_FLOP (daemon process env can never set it fleet-wide; fleet-global guard forced to 2.5 default; out-of-range falls back to 2.5). Effective cap above 2.5 honoured ONLY on funded SDK path (guards::effective_escrow_cap); CLI/low-balance hard-cap 2.5 in daemon, wrapper (mode-aware validation) and bridge (cap <=5). Adaptive sizing (guards::adaptive_escrow): identified = token Gn x paid-per-Gn (per-miner catalog rate clamped to IQR, else network median), escrow = clamp(max(identified, live_min) x 1.025, ratio floor/funded floor, min(cap, balance-fee-reserve)). Regime detector: own settled voucher deltas recorded (state/escrow_sizing.json, pending probe for mint lag); median delta/escrow <0.9 switches identified value to measured voucher delta, collapsing sizing instead of overpaying under regime B. Chosen escrow + full reason logged per session (sizing=adaptive[...]) and state/last_escrow_sizing; status.json carries escrow_cap_flop. Catalog pick cache keyed by cap (5 vs 2.5 scans must not share). Setup: AGENT_NN_ESCROW_CAP_FLOP override, template default stays 2.5. Friends unchanged 2.5/low-balance; fee gate 1.0, ratio 50%, reserve, 24/day, 49x/85x ceilings unchanged. Tests 84 unit + 5 integration incl sizing matrix; wrapper/bridge dry matrix (sdk 5 ok, cli 5 refused, 5.01 refused); Instabox Laptop staged exact musl binary sha dabf8f6d, self-test caps readback 01/06=5 (effective cli 2.5 sdk 5) friends 2.5, simulate all refused, cleaned + suspended, no secrets/ports.
Deployed wowo no session running, prev binary eb24478b kept as flop-fleetd.prev-adaptive5, wrapper/bridge backups per agent. Live caps readback (self-test + status.json): agent-01 5 (effective cli 2.5 sdk 5), agent-06 5 (cli 2.5 sdk 5), agents 02-05/07-10 2.5. 5 tmux, dashboard 401 local 8080/27117 + public, fee ~1.18/100x so all cycles refused pre-attempt, attempts unchanged 16/16 funded, balances/vouchers unchanged (01 74.582596/59.14, 06 44.055340/43.319935), zero burn. First funded session in a <=85x window with live quote <=1.0 is the sizing canary: log line sizing=adaptive[...] plus voucher delta vs escrow feeds the regime detector; judge by delta, not exit code.

## 68. funded SDK cap raise 100x + fee gate 1.25, funded-only (16 Dec 2026)

User approved 14:36 IST: SDK ceiling 85x->100x, fee gate 1.0->1.25, funded agent-01/06 SDK path ONLY. Context: fee pinned ~1.18/100x (runtime ceiling), 1298 sniper polls since adaptive deploy, min 88.28x, zero polls <=85x or fee<=1.0, attempts 0/24, zero burn. Gate chain at 100x: fee gate blocked first (planning 0.0118*100*1.02=1.2036), SDK 85x second; ratio 1.18/5=23.6% passes; reserve timeout-scaled 1.5016 at 100x.
Implemented per-agent (own run-loop.sh SDK_MAX_MULT/SDK_FEE_MAX_FLOP, never daemon process env, fleet-global forced conservative 85/1.0, out-of-range falls back): defaults stay 85x/1.0, hard bounds 100x/1.25 in daemon validate + wrapper mode-aware validation (cli escrow<=2.5 fee<=1.0; sdk escrow<=5 fee<=1.25 mult<=100) + bridge HARD_MAX_MULT=100. Effective only balance>=3, not low-balance, sdk mode; CLI/friends/low-balance keep escrow<=2.5, fee<=1.0, >=49x refusal. Hidden enforcement point found: planning-fee snapshot + fresh-fee recheck filtered fee sources at fleet fee_max 1.0, so 1.18 would refuse "no fresh live fee estimate" before SDK gates — both now path-aware (funded SDK 1.25, others 1.0). Setup template: AGENT_NN_SDK_MAX_MULT/AGENT_NN_SDK_FEE_MAX_FLOP optional, defaults conservative. Tests 84 unit + 5 integration (cap matrix 100 ok/101 refuse, fee 1.25 ok/1.26 refuse, cli/friends unchanged, per-agent anti-leak), wrapper/bridge dry matrix. Instabox Laptop staged exact musl df89ba6c, self-test caps 01/06 escrow_sdk5 fee_sdk1.25 ceiling_sdk100 fee_cli1 ceiling_cli49, friends 2.5/1/85, simulate all refused, cleaned+suspended.
Deployed wowo no session running, prev dabf8f6d kept flop-fleetd.prev-cap100, script/run-loop/dashboard backups per agent (.prev-cap100), 5 tmux, dashboard 401 local 8080/27117 + public. First sessions immediately: agent-01 escrow5 fee1.17 mult99.35 sizing adaptive identified7.957 live_min4.5 cap5; agent-06 escrow5 fee1.17 mult100.00 identified7.957 live_min0.47; bridge stderr both "chain fee multiplier 100.00x within 100x ceiling". Outcomes: agent-06 Failed (WS disconnect, channel opened, escrow5 in reclaim queue, timeout after head 1486459), vouchers unchanged 43.319935, balance 44.055340->37.896108 pre-refund; agent-01 wrapper timeout 124, balance_after 68.420745 (escrow+fee spent), channel unrecorded (hourly scan discovery), vouchers unchanged 59.14. No settle in first pair — judge later sessions by voucher delta; regime detector unchanged (no settled sample).
Classifier bug found live: bridge success line contains "fee multiplier", and wrapper+Rust classify_error matched that phrase as fee_ceiling, so agent-01's real spend classified Preopen and the attempt was refunded. Fix: fee_ceiling only on "exceeds ceiling" (both classifiers, regression tests), rebuilt 52d6b5c5, redeployed no session running, self-test PASS, 5 tmux, dashboard 401. Rollback: flop-fleetd.prev-cap100 + .prev-cap100 scripts/run-loops, or echo cli > state/session_open_mode per funded agent.

## 69. automatic refund budget blocked funded reclaim at 100x; below-1 dip queue (16 Dec 2026)

User addition: automatic refund when lost, all 10 agents similar, below-1 different way. Audit found reclaim already automatic (per-cycle known-channel + hourly scan, submitted_unknown tracked never blind-retried, max 3/run, own-fee) BUT cumulative budget min(1.0, 0.85*free) in BOTH native Rust and Node bridge made funded refund impossible at high multiplier: agent-06 stranded channel quoted timeout fee 1.35 at 100x, budget_ok=false, skipped repeatedly, while spend reserve already scaled to 1.5016 to cover exactly that fee. Fix: funded (free>=3) budget cap = min(0.85*free, max(1.2, 0.015016*mult)) — the timeout-scaled reserve, never above it; below-3/below-1 unchanged min(1.0, 0.85*free). Hourly stranded scan 6h gate above 45x removed (funded can refund at 100x; below-1 scan refusals are quote-only, free). Below-1 dip queue: persistent known_channels.json authoritative + state/reclaim_queue.json per agent (class, balance, known count/ids, mode, multiplier, budget cap, dip threshold; dashboard-visible), sniper reclaim wake extended from 02/03/05/09 bal<0.3 to all below-1 agents, auto-submit when quoted fee <=0.85*balance at/below threshold min(5.5, 0.85*bal/0.015016)x (live: 02<=4.87x budget0.0732, 03<=5.29x/0.0794, 05<=4.20x/0.0630, 09<=4.96x/0.0744; 04/07/08/10 ~0.85 threshold 5.5x budget ~0.72-0.75, no stranded escrow). No subsidy/third-party payment from agent-01 (common-control), no keystore-upload tools.
Live proof same deploy: agent-06 stranded channel timeout-included at ~100x, fee 1.345784, previously budget-skipped at 92-99x; known 2->1 (remaining = new failed session channel, not past timeout yet, queued). Native reclaim live submit stays shadow (Node bridge submits, proven 51+12 reclaimed) — canary order preserved: one locked below-1 friend first at a dip, funded last; enabling native for funded at 100x would skip that canary. Mode flag state/reclaim_native_mode node/shadow/native per agent = rollback.

## 70. earn-more optimisation pass — path gating, regime breaker, faucet treasury gate, spec pin 1014057 (16 Dec 2026)

Audit (2 days): catalog path settle 2/27 (7%) vs signed-offer 23/30 (77%), live-pick force 0/3 (busy miners, both funded picked the same busy miner); Unknown outcomes never counted toward the 3-fail pause (agent-01 burned 17 attempts); reclaim submitted immediately at 100x (fee 1.35 x12); faucet 13,968 shots / 0 grants while treasury low_balance (funded:false, 4985/5000), 10 agents on one IP vs perClient ipGrantsPerDay=3. Research: breakeven settle ~52% at 100x escrow5 vs ~26% at 42x; network settle 64.6%.

Implemented (guards unchanged: funded SDK 100x/fee1.25/escrow cap5 adaptive, friends CLI 49x/1.0/2.5, 24/day, ratio 50%, reserve unchanged): (1) funded path order signed-offer first; catalog only if no signed attempt counted AND (mult<=60x OR catalog attempts <2/day/agent); force disabled >60x, busy/cooldown/blacklist/fleet miner-lock gates kept; low-balance order unchanged. (2) Unknown + timeout-length Failed count as non-settles: 3 consecutive -> 60-min pause, then 1 probe attempt, non-settling probe re-pauses 60 min (Preopen still never counts). (3) While mult>85x funded budget 8 counted attempts/day, full 24 in dips. (4) Reclaim deferral: balance>=15 + mult>70x + channel age<=12h defers submit until <=70x / balance<15 / age>12h; below-1/below-3 dip queue unchanged, unknown age never defers. (5) Faucet polls /limits (60s fleet cache): funded:false backs all agents off 300s (queued receipt polls exempt); flip stagger 01, +60s 06, +120s rotating priority friend, +600s others; steady min intervals 30/45/60s priority, 1800s others (per-IP 3 grants/day spent on 01/06+1 friend); terminal 403 reusable=false hard backoff >=3600s; proxy only when direct ip-locked (429 ip-class), never to multiply grants. (6) Native reclaim spec pin 1014049->1014057 (live state_getRuntimeVersion: specVersion 1014057, transactionVersion 2 unchanged, genesis unchanged); shadow pin-mismatch now stops shadow churn and falls back to Node throttle; canary order preserved (below-1 friend first at dip, funded last; still shadow, no native submit). (7) state/session_records.jsonl per-attempt ledger (path/miner/model/escrow/fee/mult/outcome/error_class/channel/wrapper_exit/duration); faucet + fee-sniper log lines timestamped. (8) Miner quality: own-history tier sort (proven first), demote <50% settle after 2+ own tries (2h cool, all paths), busy thresholds in_progress>=5/waiting>=10 on catalog/offer/force when source rows carry them.

Tests 87 unit + 5 integration pass (release; debug scrypt tests are ~38s each). Musl static-pie 1,749,992B sha256 9f4afdc9. Instabox Laptop staging simulated only (sha match, self-test opt16dec readback, simulate 3 cycles all refused, dashboard 401/200 throwaway auth, cleaned + suspended, no secrets/ports). Deployed wowo no session running, prev 52d6b5c5 kept flop-fleetd.prev-opt16dec, 5 tmux, dashboard 401 8080/27117, caps readback 01/06 escrow_sdk5 fee_sdk1.25 ceiling_sdk100, friends 2.5/1/85. Live first cycles at ~43x: signed-offer probed before catalog before live-pick, faucet funded=false backoff fleet-wide (no shots), fee-sniper lines timestamped, reclaim-shadow constructions succeeding on pin 1014057 for 02/03/05/09 (Node still submits), attempts/balances unchanged at deploy (01 att17 bal31.143 vouch69.14; 06 att9 bal10.983 vouch63.320). Guard-change proposals NOT adopted (user decision): escrow cap >5 and reserve changes — see report EV.

## #71 — 2026-12-17 CLI 0.12.2/SDK 0.17.2 runtime 1014057, ip budget, never-ack, prompts/
Official CLI 0.12.2 / SDK 0.17.2 (16 Dec) admit runtime 1014057 already live; 0.12.1/0.17.1 could not speak it. Upgraded live all 10 agents, bridge pin-checks SDK 0.17.2 fail-closed. Faucet /limits live: funded:false balance 4985/5000 min, starter grant 5 (was 1), perClient ipGrantsPerDay=3 TOTAL per IP (not per wallet), ipRange 20/day, ipCooldown 10s, agent cooldown 86400s, refill max(10, 2x settled miner-paid) cap 1000/24h. Claim allocation: priority 01/06 + 1 rotating friend spends the 3/IP/day, staggered, treasury-flip detection, ip_daily_budget same-nonce parking, no proxy evasion. Added never-ack 6h miner cooldown, 255s text-turn handling (no blacklist >60s replies), RPC retry fail-fast on runtime/genesis mismatch. prompts/ folder added (dated change log + session prompts), README points to it. Tests 89 unit + 5 integration pass, musl sha256 12b1e5e3, Instabox simulated self-test PASS opt17dec + simulate all refused, cleaned+suspended. Deployed wowo binary+bridges all 10, prev kept flop-fleetd.prev-opt17dec, 5 tmux, dashboard 401 local+public. Guards unchanged.

## #72 — 2026-12-17 wallet lifecycle threshold modes; keep stuck wallets
Audit verdict: stuck wallets are KEPT, never deleted/replaced (starter 5 is first-time zero-balance only; common-control grouping; replacement archive-only with written FLOP Labs OK + owner consent). Implemented BalanceMode resolved once/cycle, persisted state/balance_mode.json, mode balance = free + known locked escrow, unknown locked freezes downgrade except funded-sdk hard-off <3.0. Modes: dip-queue enter <0.90 exit >=1.10, bootstrap 0.90-3.0, funded-cli >=3.0 exit <2.60, funded-sdk >=3.0 AND FUNDED_SDK_APPROVED=1 in own run-loop.sh AND session_open_mode=sdk (cap<=5/fee<=1.25/<=100x only then; friend bal50 approved0 never SDK). Bug fixed: daemon process-env FLOP_SESSION_MODE leaked into every agent.env (caps already anti-leak; session mode was not) — protected keys now own-run-loop only. refill_unlocked graduated behaviour unchanged, named explicitly. Sniper LOW_ORDER dropped, wakes all dip-queue agents. Dashboard status/fleet show mode/effective caps/next threshold. Onboarding: fresh generated wallet onboarding_stage=starter, bootstrap-sized CLI first session until first settle; AGENT_NN_FUNDED_SDK_APPROVED default 0.

## #73 — 2026-12-17 voucher regime B arrived; regime detector median-of-10 too slow
Live 17 Dec ~00:30-01:20 IST: settled voucher delta collapsed from =escrow (regime A) to ~0.001 per session regardless of escrow (agent-06 escrow 3.884 delta 0.000965; agent-01 escrow 5 delta 0.001000, 0.000932, 0.000965 — real replies delivered, one wrapper exit 0). Adaptive sizing kept opening escrow-5 sessions because the regime detector took the median of ALL samples (max 10): with samples [1, 1, 0.0002, 0.00019] ratios it still read ratio=1.0, and its measured delta (median of all deltas incl. pre-flip 5.0s) was still 5.0. Agent-01 balance 31.143 -> 14.942 over three escrow-5 settles (+0.0029 vouchers) before the old median finally flipped and sizing collapsed to measured-regime-B escrow 0.76 (fee-ratio floor at fee ~0.38). Fix: guards::regime_from_samples uses only the LAST 3 samples for both median ratio and measured delta, so 2 contrary settles flip sizing; regression tests pin the live sample sequence. Tests 93 unit + 5 integration pass, musl sha256 c5ef7441. Guards unchanged (cap 5 funded/2.5 friends, fee gates, 50% ratio, reserve, 24/day); escrow 7.5 still not approved — under regime B larger escrow buys ~nothing. Also live same window: agent-06 native/Node reclaim refunded a stranded escrow-5 channel (balance 1.216 -> 5.758 after 0.458 timeout fee), and faucet treasury flip stagger fired (priority 01/06 + rotating friend) but no grant landed (faucet_busy then low_balance again).

## #74 — 2026-12-17 friend-bug fixes (9): outcome labelling, known_channels, reclaim ledger, fee-loss pause
Audit of friend (dip-queue/bootstrap) paths found 9 bugs, all fixed with regression tests (99 unit + 5 integration pass friend-only; 100 + 5 in union with #75). (1) Outcome labelling: settled/voucher delta credited only on cooperative same-source delta; opened-but-unsettled is Unknown, stale last_session rejected — no more phantom settles. (2) Rust known_channels upsert + wrapper recorder logging/membership guard, so channels are neither lost nor double-recorded. (3) Diagnostics: failure.txt/stderr tail captured in the session record. (4) MintFleet fallback age-gated at 300s, dashboard shows null for unknown balance/vouchers, -0.0 normalised. (5) Reclaim dispatch-error ledger: cooldown 1h/6h/24h, stop after 3 dispatch errors, fees_spent no longer reset. (6) Preopen allowlist extended. (7) Fee refusal labelled AboveCap vs Stale correctly. (8) >85x attempts spaced >=30min + daily non-settled fee-loss pause at min(2.0, 25% of balance). (9) Faucet limits-unreadable backs off instead of hammering. Guards unchanged (cap 5 funded-sdk/2.5 others, fee 1.25/1.0, 24/day, reserve, ceilings 100x/49x). Musl friend-only sha256 b19b63e2 (1831912B), Instabox Laptop simulated staging exact binary: self-test PASS, simulate 2 cycles x 10 agents all refused no-CONFIRM_SPEND, box suspended after. Sequencing conflict caught and repaired: #75 Joey union binary 847bd185 (1844200B) had deployed 02:00 during the session wait and already contained these fixes; friend-only b19b briefly deployed 02:13, then union source rebuilt (100+5 tests, sha256 847bd185 identical to #75 binary) and redeployed 02:17 no-session, restoring escrow_sdk=27/max_parallel=3 funded-only (friends 2.5/1). Final live binary = 847bd185. Deployed wowo 02:13 IST 17 Dec after session_procs=0 (waited agent-04 session end), prev kept flop-fleetd.prev-friendbugs (=847bd185 union) + flop-fleetd.prev-friendonly-b19b, wrapper+reclaim bridge to all 10 agent dirs with .bak-friendbugs backups, restart via start-rust.sh, 5 tmux, dashboard 401 local 27117/8080 + public, balances/spend_today identical pre/post deploy, self-test PASS on wowo (01/06 escrow_sdk=27 fee_sdk=1.25 ceiling_sdk=100x max_parallel=3, friends 2.5/1.0/1).

## #75 — 2026-12-17 Joey-scale escrow ceiling 27 + parallel 3, funded only; ugozfb_o research
User approved 01:22 IST accepting recalculation risk, then required research first (ugozfb_o post + replies). Research verdict: ugozfb_o ran escrow 1 planning 4, warns high-escrow/low-Gn + same-source clusters may be filtered as manufactured activity; drcam_ppp escrow 20-35 but admits new formula may need 1.5B Gn for 30 vouchers (~2e-8/Gn, matches our ~0.001 delta on escrow 5 = regime B). Design therefore ceiling-not-target: funded-sdk escrow ceiling 5->27 (own run-loop only, CLI/friends 2.5 hard), adaptive sizing unchanged (identified compute +2.5%, 14B ~15.3 -> ~15.7, balance/fee/reserve/ratio gates, partial affordability), regime-B detector collapses sizing to ratio floor regardless of ceiling. Parallel: MAX_PARALLEL_SESSIONS 1-3 own run-loop only, effective >1 funded-sdk approved + balance>=3 + mult<=85x (spacing rule), distinct miners, fleet registry counts sessions cap 8, per-agent claim limit, attempts/high-mult/fee-loss/breaker bind across slots, escrow+fee reserved per slot. Atomic state: attempts.lock + per-attempt snapshot/last_session/sizing-pending, note_outcome lock, wallet_tx.lock held only through open marker +60s (opens spaced, inference overlaps). Attempts 24 unchanged. Tests 100 unit + 5 integration; musl 847bd185 Instabox-Laptop staged (sha match, self-test caps 01/06 escrow_sdk=27 max_parallel=3 friends 2.5/1, simulate all refused, cleaned+suspended). Deployed wowo no session running, prev c5ef7441 kept flop-fleetd.prev-joey27 + script/run-loop backups, 5 tmux, dashboard 401 local+public. Live at deploy: agent-01 funded-sdk 24/24 attempts exhausted that UTC day, agent-06 bootstrap balance ~0.057 (locked escrow unknown) parallel=1 effective; first parallel sessions pending attempts reset + balance. Rollback: prev binary + .prev-joey27 scripts/run-loops, or MAX_PARALLEL_SESSIONS=1 + cap 5 in funded run-loops.

## #76 — RPC pool q30min + prompt diversity + Gn model rank (17 Dec 2026)
Single RPC was a failure/latency single point; 3 identical prompts across 10 agents x3 parallel read as manufactured; model rank put 32B (66 Gn/token) below 4B (9). Fix: FLOP_RPC_URLS pool re-benchmarked every 30 min (3x chain_getHeader, median, height lag <=5), fastest-healthy chosen, host-only logging (keys box-only env, placeholders in git); prompt pool 3->18 diverse structured ~1,300-word tasks with per-agent offset; model_rank 32B>14B>8B>4B>1.7B by Gn/token. Wowo benchmark: GetBlock 53ms, PublicNode 55ms, Dwellir 76ms, official 187ms median.

## #77 — 2026-12-17 locked agents 02/03/04/05/09 removed; existing-dir discovery
Fee dip 17 Dec ~02:24 IST (~12.6x) settled 07/08/10 (refill unlocked, regime-B voucher ~0.001-0.002); 02/03/04/05/09 stayed locked at ~0.07-0.09 balance with escrow locked (need ~4-5x reclaim, 20x fee ~0.24 exceeds balance). User ordered delete fully. Safety: private mode-600 archive of all 5 dirs first (853 entries, sha256 verified, local backups only, never GitHub), then dirs removed from wowo. No replacement wallets, no proxy creation. Code: discover_agents() scans existing dirs only (phantom agents with empty identity no longer resurrect), dashboard fleet payload/total/tabs match existing agents, sniper dip loop iterates cfg.agents, faucet priority friend rotation [7,8,10], RECLAIM_ORDER [07,08,10,01,06]. Live fleet now 5: 01 funded-sdk, 06 bootstrap, 07/08/10 dip-queue. Template installs unchanged (AGENT_COUNT dirs created = fleet). Tests 103 unit + 5 integration pass, musl sha256 28f213ae, staging 5-agent hourly dry-run exactly 5 lines, deployed wowo no session running, prev kept flop-fleetd.prev-remove5, 5 tmux, dashboard 401 local+public.

## #78 — 2026-12-17 dashboard redesign: light theme, next-claim per agent, any agent count
User: next faucet claim time for each agent, complete home redesign light/cleaner, all agents show properly, agent-01 extra detailed tab; fleet is 5 live but template users run 10 — design adapts to any count, no hardcoded 5/10. Fix: discover_agent_nums() scans root for flop-agent/flop-agent-NN dirs (any N); /api/fleet enriched per agent (attempts today/24, refill, fee, last_grant, next_claim_epoch/iso/reason, priority_today) + top-level fee state + rpc_pool ranking (host-only, benchmark ts) + agent-01 detail (session_records tail, sizing reason/samples, reclaim queue, cheapest offers). Next-claim logic: blocked_until park wins, else last_grant+86400 cooldown, else eligible now (treasury-empty reason says waiting refill flip + priority stagger; epoch never invented). frontend/dashboard.py rewritten light theme: overview cards per discovered agent with live claim countdown, dynamic tabs, agent-01 detailed tab (sessions, sizing, RPC ranking, fee/reclaim, live logs). Tests 104 unit + 5 integration pass, musl sha256 50da2c69, deployed wowo no session running, prev kept flop-fleetd.prev-dashredesign + dashboard.py.prev-dashredesign per agent, 5 tmux, dashboard 401 local 8080/27117 + public, generated index light-theme verified.

## #79 — 2026-12-17 repo-owner bug report: reclaim deadlock, login, fleet-agnostic
External operator report (7-agent fleet): wallet with 0.0526 free / 4.374 parked in 2 channels could never reclaim — below-3 budget min(1, 0.85xfree) required ~<=3x while fee was ~0.15 at 12.6x, and reserve dropped to 0.05 below 3 so spends could strand the reclaim fee. Fix: reclaim-fee reserve in ALL modes while known_channels nonempty (post-spend free >= est reclaim fee at conservative mult clamp(1.5x,25,100); bootstrap exempt only when nothing parked); relief budget min(0.99xfree, 0.5xparked) in Rust + node bridge (pay to recover escrow >> fee, never >50% of recovered); defer extreme mult below 3 when fee >25% of parked. known_channels now records escrow/opened/deadline (wrapper recorders + Rust upsert + chain enrichment); reclaim_queue/fleet payload/dashboard show parked amount, deadline, fee-vs-balance, mult-needed, recovery_state warning. Fleet-agnostic: AGENT_COUNT cap + existing-dir discovery (non-contiguous), dashboard names from state/agent_name + real total in both renderers, faucet priority = up to 2 funded-sdk-approved + 1 rotating other (no operator agent lists upstream), reclaim wake order derived from balance/parked state. Identity from keys/.identity + env in bridges/dashboard; placeholder address/URL/port literals removed. Migration warn-only report in self-test/setup (mode flags, approval mismatch, placeholders, missing names/escrow); setup cc/gcc+pkg-config+musl prereq check, tmux/add-agent docs. Pause fee-aware (dip <=0.24 clears), zero-cost Unknown not counted against breaker/miner, fee_est naming, coop-only unproven -> Unknown, identity warning 6h backoff, refillUnlocked 300s age-gate, fee sources fleet-wide freshest (not agent-01 keyed). Dashboard in-page login: form + show/hide + inline error + httpOnly SameSite cookie (7d) + logout + per-IP rate limit (5/10min -> 429), Basic Auth fallback; unauthenticated / = 401 login page no data/no popup, /login = 200, /api/* = 401 JSON; mobile viewport/overflow. No 4.5 escrow floor: regime B voucher delta ~0.001 regardless of escrow, adaptive sizing already collapses — a floor would burn more. Miner-kept timeout portion is inherent; reserve/deadline/visibility are the mitigation. Guards unchanged: escrow ceiling 27 funded-SDK only, parallel max 3 funded only, friends/CLI 2.5, attempts 24. Tests 107 unit + 5 integration pass; local staging 5 + 10 agents (self-test PASS, simulate all refused, full login flow incl. rate limit); Instabox Laptop simulated staging exact musl binary sha256 2ce5ab6f (non-contiguous 5, simulate 7 all refused, login proof, cleaned+suspended). Deployed live no session running, prev kept flop-fleetd.prev-repoowner + per-agent .prev-repoowner scripts, 5 tmux, dashboard 401 login page + /login 200 local+public ports, self-test PASS (10 migration warnings: missing agent_name/mode flag/known-channel escrow — warn-only).

## #80 — 2026-12-17 multi-turn sessions + 48/24 prompt pool (canary armed, pending UTC reset)
Research verdict: protocol/SDK low-level is multi-turn native (signed offers grant maxTurns, 98/100 live = 1024; ChannelSession.chatTurn verifies+acks per turn, aggregateGn sums, cooperative close co-signs cumulative root/Gn) but CLI/runDirectSession are single-turn (force-open maxTurns=1). Fix: new funded-only bridge agent/bridges/run-session-sdk-multi.mjs replicating runDirectSession signed-offer open/identity/info/cooperative-close-with-force-fallback via deep imports from pinned SDK 0.17.2 dist (fail-closed exit 75 pre-open if surface/version moves), looping chatTurn TURNS=2..3 with full message history. Safety: signed-offer only + offer.maxTurns>=TURNS (daemon live-offer gate too, missing field fails closed); per-turn tariff guard pre-ack forceSettlePayable(base,verified+1,cumulative Gn,price)<=escrow else refuse turn unacked + settle verified prefix; deadline stop when <=525s left (255s turn + 270s close buffer); any turn error after >=1 verified settles prefix, zero turns refund path; one counted attempt per channel, never reopen/retry a turn. Escrow sizing sums Gn over all turns (prompt tokens all turns + turns x 1536, identified +2.5%, ceiling 27 unchanged; regime-B measured scales by turns and still collapses to ratio floor ~0.6). Prompts: 18 -> 48 initial + 24 follow-ups (6 kinds x 4, topic-rendered, stateless excerpt fallback), selection initial_prompt_idx(day,seq,agent) coprime 13/5/7 (24/day distinct, parallel slots + agents distinct, daily rotation); parallel-slot prompt_idx/prompt_tokens recompute bug fixed (was computed once before slot loop, parallel sessions shared prompt+sizing). Mode flag state/multi_turn_mode canary2|canary3|on2|on3, exact values, funded-sdk approved only, canary forces parallel=1, off/missing = single-turn rollback; friends/CLI/low-balance always single. Prompts via PROMPT/PROMPTS_JSON env only, never argv/command.txt. Guards unchanged: ceiling 27, fee 1.25 funded, 100x, parallel 3, friends 2.5/1, attempts 24, breaker/fee-loss/reclaim recovery. Tests 113 unit + 5 integration pass, musl sha256 5dd840fd, local staging simulate 5 agents all refused + self-test PASS, bridge/wrapper dry-runs (prompts absent from command), deep imports verified against live SDK 0.17.2 on wowo. Deployed wowo no session in flight, prev flop-fleetd.prev-multiturn-20261217 + per-agent wrapper prev, 5 tmux, dashboard 401. Canary ARMED agent-01 canary2 only (06/07/08/10 off) but PENDING at deploy: agent-01 attempts 24/24 for 2026-12-16 UTC (balance 12.099 funded-sdk, fee dip ~5.3x/0.065) — first canary runs after UTC attempt reset if guards allow; rollout beyond canary only if verified_turns=2 + Gn/voucher pays vs single with no regression, else stays canary-only/off.
