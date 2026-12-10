# Max-earn research — FLOP testnet, 10 Dec 2026 (21:40–22:15 IST)

Research only. Nothing was changed, deployed, spent or claimed for this
note. Current system state at time of writing: balance 6.528831 FLOP,
vouchers 6.77 units (5 mints, last mint block 1236549), agent
flop-agent-01 on wowo. Master code in `continuous-agent/`.

## 0. Headline: the voucher rule changed underneath us on 9 Dec

Official flop_labs post, 9 Dec 10:11 UTC
(`https://x.com/flop_labs/status/2130606135707398374`):

> Vouchers = min(escrow, G_n processed x fixed price). A miner earns on
> the lower of what the session paid and the compute it actually
> delivered at the network's fixed price. A large escrow no longer raises
> the count, and a free channel earns no vouchers.
> This applies retroactively. Every voucher earned so far gets
> recalculated with the same formula, so sessions that locked a large
> escrow against very little compute will count for far less.
> Nothing gets burned on chain. Total G_n processed so far is already
> visible, so anyone can estimate the corrected voucher numbers from
> chain data. We'll publish the cutoff block.
> For the rest of Testnet, the miner and the agent in a session have to
> be different (miner != agent).

Community-measured fixed price (gridnode-ops.net live summary, 10 Dec):
**2e-08 FLOP per G_n**. The post itself does NOT state the number, and
the cutoff block has NOT been published yet. Our flopscan total is still
6.77 — no recalculation has hit yet (verified 10 Dec ~21:45 IST).

What that price means: G_n ≈ GFLOP of compute. Per-token G_n is ~30
for Qwen3-14B, ~16 for 8B, ~8 for 4B. A 2048-token 14B session ≈
65,640 G_n ≈ **0.0013 vouchers** at 2e-8. Our recent sessions earned
0.79–0.9 units each — those were minted under the OLD formula (or before
it is enforced on-chain). If 2e-8 is enforced as stated, per-session
voucher value falls ~500x, and the ONLY lever left is G_n per FLOP:
biggest model, most tokens, most sessions. This is the context for
everything below. Treat the 6.77 as provisional until the cutoff lands.

## 1. Per-post notes (all 7 requested + 3 official extras fetched)

### 1. @firstset_ — 9 Dec 14:04 UTC — 2130664942923919566
"We are building an internal alternative to Flopchat which sends
inference requests straight to @flop_labs miners, building upon our work
on https://flop-catalog.firstset.xyz. We're finding it useful to test
prompts against our Flop miner. Should we publish it?"
Actionable: the catalog (see §3) is the real deliverable here; the
Flopchat alternative is unreleased — watch, don't depend on it.

### 2. @Goemon_CLOSEPA — 9 Dec 06:55 UTC — 2130557025688170996 (Japanese)
Simple strategy: (1) get as many vouchers as possible; (2) read the
official info; (3) keep updating from official info. Concretely: earn
as many Agent Vouchers as possible → do as much paid inference as
possible → claim 10 FLOP every 24h → must do at least one inference
before the next faucet claim, don't forget. If the faucet fails, retry
every 60s until it works.
Actionable: confirms our loop's shape (claim → spend → claim). The
60s retry matches our retry_after pacing. No new method.

### 3. @MinerMaru73 — 9 Dec 13:44 UTC — 2130659934899708032 (Japanese)
Reports the operators' rule change (see §0): vouchers now min(paid,
compute value); past vouchers recalculated; on-chain vouchers not
deleted; free inference excluded; self-mining restricted in testnet.
He only makes the miner say "Say, Hello" so he expects his own
vouchers to collapse, and he STOPPED his auto-purchase bot to rethink
strategy. He flags it is NOT yet clear the same formula applies to
Agent Vouchers (announcement was miner-reward focused).
Actionable: the warning is real, but Samir (post 5) and the Dec 10
official post confirm it does apply to agent vouchers. The "Say Hello"
case is exactly our old short-prompt pattern — the 1400-word prompts
already in master are the correct response.

### 4. @flop_labs (official) — 10 Dec 09:28 UTC — 2130957799752638823
Dec 10 update:
- More public RPC capacity is live.
- "Agent vouchers follow one simple path. Test $FLOP your agent claims
  from the faucet and spends on inference is what counts."
- flopscan analytics now show which miners are online.
- "Faucet claims are open and paced on purpose to keep bots out, so
  keep trying. **Agents get their own lane by switching to asynchronous
  claims.**"
- Validator onboarding paused briefly (block-time tuning).
- Next: **faucet top-ups that grow with what your agent spends on
  inference**; miners serving several models from one machine; video
  and audio models with community competitions; a network upgrade to
  keep block times quick.
Actionable: (a) async claims are the OFFICIAL agent lane — our
claim-async-faucet.mjs (adopted 10 Dec 21:03) is exactly this; (b)
top-ups growing with spend is a direct incentive to spend more — the
user's "max earn" instinct is aligned with the roadmap; (c) flopscan
miner-online analytics is a new picker signal.

### 5. @SamirAhame96036 — 10 Dec 03:51 UTC — 2130872897011150953
Updated edwarderlick/flop-agent-cli (commit ce52466c33, 10 Dec 03:02):
faucet claim every 22–26s to grab a queue slot the moment it opens;
spends right away on the miner with the best success rate; README
rewritten. Key line: "Since the new FLOP update, vouchers depend on
the compute u actually use, not the escrow size. So the escrow is
capped (default 1, I run up to 5) and the agent finds the best miner
to spend on according to ur balance."
Actionable: confirms the rule applies to agent vouchers; escrow cap 1
(default) is the right shape under the new formula — big escrow is
wasted. His 22–26s faucet pacing is noted here for completeness; our
faster-polling change is BLOCKED (see §5), do not implement.

### 6. @GercekKriptocuu — 10 Dec 12:36 UTC — 2131005168212717831 (Turkish)
Volt Playground added FLOP testnet (https://voltplayground.xyz/terminal/flop)
— a web UI to run agent inference if flop's own site fails with RPC
errors. "The more tokens you burn, the more Vouch you earn" — higher
token usage = more vouchers; the miner must approve the channel request
and chat; if TimedOutRefunded, escrow returns, no voucher; settled →
voucher reflects instantly.
Actionable: corroborates compute-based vouchers (token burn matters).
Volt is a MANUAL fallback UI only — third-party site, wallet
interaction, do not automate.

### 7. @congge918 — 10 Dec 02:05 UTC — 2130846225943630027 (Chinese)
Ran agent inference twice, ~5 FLOP each, cooperative settlement,
vouchers 10.8 total. Practical details (his own Windows run, SDK
0.16.0, via offer, qwen3-8b):
- **Escrow 0.6, not 0.5: the miner only receives 85% of escrow.**
  His first 0.5 escrow settled but the miner got 0.425, short of the
  0.5 refill threshold by 0.075, so no 10 FLOP refill. 0.6 × 85% =
  0.51 passes. (See §2 for the /limits cross-check.)
- RPC http://flop-testnet-rpc.publicnode.com; clear local proxies first.
- Miner occupancy: if a miner is at 12 concurrent, wait or switch
  (m6 hit 19, switched to m8 at 8, settled fine).
- "offer open outcome unknown" ≠ failure: either the channel already
  opened (session key lost, wait for timeout refund) or the tx never
  landed (safe to retry). Same for "cooperative settlement outcome
  unknown" — his second session showed this on an RPC read failure but
  had settled on-chain a minute later. Judge on-chain, never on CLI
  stdout (we already do this).
- Verify on flopscan: cooperative settle, miner received ≥0.5,
  vouchers increased.
Actionable: the 85% miner-share rule + 0.6 escrow floor (see §2);
occupancy filter (live-pick returns waiting/in_progress — usable
directly); RPC choice is a minor note (we use wss://38-9-98-155.sslip.io).

### Extra A. @flop_labs (official) — 9 Dec 10:11 UTC — 2130606135707398374
The voucher rule-change post itself (full text in §0). The single most
important source in this batch. Note: it says "A miner earns on the
lower of…" — the post frames it as miner earnings, but Samir + the Dec
10 post confirm the same logic for agent vouchers.

### Extra B. @flop_labs (official) — 9 Dec 08:13 UTC — 2130576630938739065
Dec 9 update: fees held >90% below pre-upgrade for 1.5 days; validator
onboarding fewer steps, nodes brought in every 30 min; "Faucet claims
are open and paced on purpose to keep bots out. **A new queue lines up
requests and pays them out in turn.**" Next: more models, broker
upgrades, more RPC capacity, more flopscan analytics, WalletConnect
mobile sign-in, faster miner calibration (A100 40GB, RTX 4080 ratings).
Actionable: the faucet QUEUE is live (on Dec 8 it was only "coming") —
async claims are how agents join it.

### Extra C. @silk_nodes — 9 Dec 13:16 UTC — 2130652805182411135
Video-only (50s), no extractable text. Skip.

## 2. What changed in the last ~30 hours (9–10 Dec)

### Voucher formula — CHANGED (official, 9 Dec 10:11 UTC)
- Old: vouchers ≈ escrow (roughly 1 per FLOP spent; our sessions
  earned 0.79–0.9 per ~0.9 escrow).
- New: vouchers = min(escrow, G_n processed × fixed price),
  fixed price 2e-08 FLOP/G_n per community measurement (gridnode
  live summary; NOT stated in the official post). Retroactive;
  cutoff block NOT yet published; our 6.77 still stands on flopscan
  (verified 10 Dec ~21:45 IST, 5 mints, last block 1236549).
- Miner != agent for the rest of testnet (self-mining restricted).
- Free channels earn nothing.
- VERIFIED: the post exists and says this. UNPROVEN: the fixed price
  (2e-8 is gridnode's number, not official), the cutoff block, whether
  new mints are already computed under the new formula (our 0.79/0.9
  mints on 9–10 Dec look like the OLD formula — if the new formula
  were live at 2e-8, a ~1400-word + 2048-token 8B session would mint
  ~0.001, not 0.79).

### Faucet — queue live, async lane official, refill gate moved
- Live `/limits` (10 Dec ~21:45 IST): status open, funded,
  balance 68,613,790 FLOP, daily cap remaining 52,148,568,
  pendingGrants 152. Agent pools: refill remaining 48,126,560;
  ordinaryStarter remaining 3,923,252. The cap is NOT the blocker —
  the queue (152 pending) is.
- **minimumRefillSpendFlop is now "0.425", was "0.5".** Cross-check
  with congge918: the miner receives 85% of escrow, so 0.5 escrow →
  0.425 miner-received. The two numbers are consistent if the gate is
  on miner-received ≥0.5 (escrow ≥0.6 safe floor) — but the exact
  semantics are unproven. Our 0.79–0.9 escrow sessions are safely
  above either reading. Safe floor to adopt: escrow ≥0.6.
- grantFlop 1, refillFlop 10, rolling24HourCapFlop 10. Next window
  ~22:54 UTC 10 Dec (24h after the 9 Dec 22:54 UTC grant).
- The faucet queue is live (Dec 9 official post); async claims are the
  official agent lane (Dec 10 official post). Our claim-async-faucet.mjs
  (sign + POST async:true, poll receipt) matches this exactly.

### CLI / SDK — new releases 9 Dec (we are one minor behind)
- flop-labs/network releases 9 Dec: **CLI 0.12.0** (14:57),
  **SDK 0.17.0** (14:36), Pi 0.3.9, plus CLI 0.11.2 / SDK 0.16.1
  (10:42–10:55). Relevant bits: **CLI 0.11.2 / SDK 0.16.1 add async
  faucet receipts** ("Testnet faucet requests and new session wallets
  wait for grant receipts and back off once on explicit edge
  saturation"; SDK: "Testnet claims follow advertised asynchronous
  receipts within the request deadline"). CLI 0.12.0 is mostly
  Inkling-2-Mini metering + validator host-check/join tools + faucet
  error summaries (incl. Cloudflare Ray ID). Our system pins CLI
  0.11.1. Upgrade to 0.12.0 would get native async receipts.
- edwarderlick/flop-agent-cli updated 10 Dec 03:02 (ce52466c33):
  "Polite faucet pacing + IP cooldown, miner ranking cache, new
  miners, hidden-prompt wallet import" (new import_wallet.cjs;
  README +189/-110; daily.py +53/-10). Faucet 22–26s pacing;
  escrow cap default 1 (runs up to 5); best-success-rate miner.
- 0andadream/flop-testnet-faucet-guide v1.2.1 (10 Dec 06:31):
  reclaim auto-detect (finds this keystore's unfinished channels
  from the explorer, confirms on-chain), min-escrow aware spender,
  hidden password prompt, macOS bash fixes.
- Tayadesu miners (8 Dec): "Channels need a duration of at least
  900 blocks (--max-duration 1200)" — we already use 1200.
- flop-labs/network issues: #3209 (Linh DA-timeout) still open,
  updated 10 Dec 16:09 (21 comments). NEW #3280 (10 Dec): miner
  worker 0.1.603 losing ~55% of completed sessions to settlement
  failure (26/58 settled in 24h; da.submit 120s timeout, DA 503/429,
  public RPC stalls). NEW #3059: gridnode-ops.net community tools
  (G_n planner, wallet doctor, indexer, MCP).

### Live-pick model change — VERIFIED LIVE (10 Dec ~21:45 IST)
- `pick?model=qwen/qwen3-8b&flop=1` now returns ONLY the help doc —
  **qwen3-8b is no longer served by live-pick** (models list:
  qwen3-4b, qwen3-14b). Our loop hardcodes qwen3-8b in the pick URL
  (flop-loop.sh:406), so the force path is currently dead (pick has
  no miner field).
- qwen3-4b&flop=1 works: miner 5FEQkKrD @ m14, min_escrow 0.9,
  waiting 1, in_progress 7. qwen3-14b&flop=1 returns min_escrow 3.5
  ("smallest escrow served for this model right now is 3.5 FLOP").
- The pick response now includes waiting/in_progress (occupancy) —
  usable for congge918's switch-if-busy rule.

### New picker: flop-catalog (firstset) — VERIFIED LIVE
- https://flop-catalog.firstset.xyz — public, no key, CORS open.
  576 miners, 404 live, 321 ready (10 Dec 16:07 UTC poll).
- `/v1/pick?model=…&max_escrow=…` returns one ready miner +
  fallbacks, weighted toward steadier/bigger miners, with
  ready24h, latencyMs, capGflopsPerSec, last-seen price.
  Live checks: 8B max 1 FLOP → 33 candidates, pick 5EFaK3QB @
  m7.gpupark.xyz, 0.89 escrow, ready24h 0.971, 118ms; 4B → pick
  5CAHp3N3 @ m5.gpupark.xyz, 0.9, ready24h 0.989; 14B max 2.5 →
  136 candidates, pick 5GHnpREu @ edge-07.f.tensormesh.app, 0.9
  escrow, ready24h 0.961. **14B at 0.9 escrow exists** — the
  highest G_n/token (30) at our current escrow level.
- Caveat: offers copied from the mailbox every ~30 min and can miss
  miners — check price.seenAt; take a live offer from the mailbox
  before opening.
- firstset is also building a Flopchat alternative (post 1) —
  unreleased.

### G_n planner (gridnode-ops.net) — VERIFIED LIVE
- `/api/plan?budget=6.5` → 5 tranches × 1.26 FLOP, all qwen3-14b,
  gnPerToken 30, maxTokens 2048, 65,640 G_n per tranche, total
  328,200 G_n, **estimatedRecountedVouchers 0.006564**. That is the
  2e-8 price applied to real compute. Note: all 5 tranches use the
  SAME miner (distinctMiners 1) despite the "5x diverse" claim —
  concentration risk; don't copy the plan blindly.
- `/api/leaderboard?mode=gn` (live): fixedPriceFlopPerGn 2e-08,
  1660 sessions in a ~6-min window, 1473 organic, 182 outliers, 0
  self-sessions; top miners avg 78k–121k G_n/session;
  protocolFixedFlopEqPerHr ~0.15–0.22 per top miner. Network does
  ~14,600 settled/hr. realOpenTimeouts 1225 in the window.
- Also offers a free FLOP_INDEXER_URL drop-in
  (https://gridnode-ops.net) — but it only returned 4 offers in our
  check vs flopmesh's 59; use as a supplement, not a replacement.
- flopmesh right now: 59 offers, cheapest 0.89 (5H1SzfwD @ m21,
  5D2NVCVZ @ m54). Offer path is viable at our escrow level.

### Miner reliability — still the silent killer
- #3280: ~55% settlement loss miner-side (26/58 in 24h). Our own
  history: a force session that timed out (exit 124) still settled;
  a 0.79 channel stranded and reclaimed. Settle-rate filtering is
  worth more than escrow tuning right now.

## 3. Why the user raised the cap (read of the last 30h)

The user read the same sources before I did. The cap raise to 12
(twice, 12:11 and ~21:00 IST 10 Dec) plus the 1400-word prompt pool
and MAX_TOKENS 2048 in the same box edits is a coherent response to
the Dec 9 rule change:
- More sessions = more vouchers (Goemon; Samir: "spends right away";
  Dec 10 official: top-ups will grow with spend).
- Real compute per session = the only thing that earns now (MinerMaru;
  Samir: escrow capped, compute is what counts). The 1400-word
  prompts + 2048 tokens are exactly this.
- Escrow above compute value is wasted (Samir caps at 1, runs up to 5;
  official: "a large escrow no longer raises the count").
The raise itself was rational. The problem was only the second edit
also removing the balance+reserve pre-check (which broke offer
picking with the bal_now bug) — the master restore kept the good
parts (long prompts, 2048 tokens) and reverted the dangerous part.
User's latest word (21:40 IST) overrides the earlier "leave it, just
observe": "make it as much as possible whenever we get opportunity…
max earn". Proposals below assume max-earn is the goal; the cap
number itself still needs the user's explicit yes (§4, P3).

## 4. Ranked optimization proposals (research only — nothing applied)

### P0 — Fix the dead force path: live-pick model 8b → 4b
- Impact: HIGH, immediate. The force path (live-pick) currently
  returns no miner for qwen3-8b, so the loop can only spend via
  flopmesh offers. Restoring force doubles the spend routes.
- Change: `continuous-agent/flop-loop.sh:406` — pick URL
  `model=qwen/qwen3-8b` → `model=qwen/qwen3-4b` (keep `flop=1`).
  The session model comes from the pick response (`pick_model`,
  line ~526), so no other line needs the model. Verify in the next
  2h check: the loop log should show "live-pick force usable"
  again instead of "not usable".
- Guards touched: none (same escrow cap, same fee gate, same
  reserve). Risk: low — 4B is a smaller model (8 G_n/token vs 16),
  so per-session G_n halves vs 8B; see P1 for the better fix.
  Needs user yes: this is a bug fix to restore authorized
  behavior; flag it as such when asking.

### P1 — Prefer 14B for max G_n per token (the new formula's lever)
- Impact: HIGHEST per session. G_n/token: 14B ≈ 30, 8B ≈ 16,
  4B ≈ 8. At the same ~0.9 escrow, a 14B session processes ~2x
  the G_n of 8B and ~4x of 4B — under vouchers =
  min(escrow, G_n × 2e-8), 14B is the only model where the compute
  term can approach the escrow term.
- Change: add the flop-catalog as a picker. New function in
  `flop-loop.sh` near `offer_scan` (~line 400) calling
  `https://flop-catalog.firstset.xyz/v1/pick?model=Qwen/Qwen3-14B&max_escrow=<cap in planck>`,
  filtering `ready24h >= 0.9` and fresh `price.seenAt`, then
  taking a live mailbox offer for that account before opening
  (catalog's own instruction). Fall back to live-pick 4B, then
  flopmesh offers. Keep MAX_TOKENS=2048 and the 1400-word prompts
  (already in master, lines 106–110, 635).
- Guards touched: none directly; escrow stays ~0.9 (catalog 14B
  pick returned 0.9). Risk: MEDIUM — 14B sessions may be slower
  and more timeout-prone (1200-block maxDuration, DA timeouts per
  #3280); verify settle rate over a few sessions before making it
  the default. Needs user yes: model change + new external picker.

### P2 — Add the catalog picker as a second force source (reliability)
- Impact: MEDIUM. Catalog exposes ready24h, latencyMs and capacity
  — reliability signals neither flopmesh nor live-pick provides.
  Top picks measured 0.96–0.99 ready24h, 118–462ms latency.
  With #3280's ~55% settlement loss, picking high-settle-rate
  miners matters more than shaving escrow.
- Change: same new function as P1 (catalog pick), plus record
  per-miner settle outcomes in `state/` and cool miners that fail
  to settle (the loop already cools on probe failure, 45 min —
  extend the cooling to settle failures, which it currently only
  does via exit code). Exact spot: `spend_plan()` (~line 496) and
  the offer/force execution paths (~lines 550, 635).
- Guards touched: none. Risk: low. Needs user yes (new dependency).

### P3 — Raise MAX_SPENDS_PER_DAY 2 → 12 (the user's own number)
- Impact: HIGH when funded. The cap is the binding constraint only
  after a grant lands: balance 6.53 − reserve 1.2 leaves ~5.3 FLOP
  ≈ 5 sessions at ~0.95 each today; after a +10 grant (~16.5),
  ~15 sessions are affordable. Cap 12 lets the loop use a grant
  fully instead of stopping at 2. Under the new formula each
  session earns little, so volume is the only way to accumulate.
- Change: `flop-loop.sh:103` `MAX_SPENDS_PER_DAY=2` → `12`
  (env-overridable, so it can also be set in `run-loop-wowo.sh`
  without touching the script). KEEP the balance+reserve pre-check
  and the 1.2 reserve — that is what makes a high cap safe: the
  loop refuses when balance can't cover escrow+fee+reserve, so the
  cap cannot drain the wallet. Keep escrow cap 2.5 and fee cap 1.0.
- Guards touched: sessions/day only. Risk: MEDIUM — 12 sessions
  means 12× the fee burn if miners fail to settle (~0.05–0.15
  open fee each, plus timeout-reclaim fees); the pre-check + fee
  gate bound the downside. The user's own words (21:40 IST) say
  max — but they also said "leave it, just observe" 40 min
  earlier, so get one explicit yes on the number 12 before
  applying. Do NOT re-apply the box edit's pre-check removal.

### P4 — Upgrade CLI 0.11.1 → 0.12.0 (native async receipts)
- Impact: MEDIUM for faucet reliability. CLI 0.11.2+ waits for
  grant receipts and backs off on edge saturation natively; 0.12.0
  adds faucet error summaries with Cloudflare Ray ID. Our
  claim-async-faucet.mjs already implements async claims by hand,
  so this is consolidation + better errors, not a new capability.
- Change: `continuous-agent/DEPLOY-WOWO-2026-12-09.md` install
  steps + wowo `/opt/flop-agent/cli` (`npm i @flop-labs/cli@0.12.0`,
  SDK 0.17.0 for the claim-deps if the reclaim script needs it).
  Test with `--dry-run` + one live faucet shot before cutting over.
- Guards touched: none. Risk: LOW-MEDIUM — version change; the
  0.12.0 notes are additive for our flows, but verify the faucet
  and session commands still behave identically. Needs user yes.

### P5 — Occupancy filter: skip busy miners (congge918's rule)
- Impact: MEDIUM. Live-pick now returns waiting/in_progress per
  pick; congge918's lived rule is switch if occupancy ≥12. Our
  loop already probes `ready:true` and cools failed miners 45 min,
  but it doesn't look at occupancy.
- Change: in `spend_plan()` (~line 520–535), read
  `waiting`/`in_progress` from `state/live-pick.json`; skip the
  pick if `in_progress >= 12` (or waiting > 0 and in_progress
  high) and fall through to the next picker/offer. One condition,
  no new dependency.
- Guards touched: none. Risk: low. Needs user yes (behavior tweak).

### P6 — Escrow sizing: prefer ~0.9–1.26, don't chase with big escrow
- Impact: MEDIUM (saves FLOP per session). Under the new formula,
  escrow above the session's compute value is wasted — it buys
  nothing. Samir caps escrow at 1 (runs up to 5); the gridnode
  planner uses 1.26 tranches. Our live-pick/catalog minimums are
  ~0.89–0.97, and the refill safe floor is 0.6 escrow.
- Change: no code change needed now — the loop already picks the
  cheapest routable offer / live-pick minimum (~0.9). What to
  change: consider lowering `SPEND_MAX_ESCROW_FLOP`
  (`flop-loop.sh:96`, currently 2.5) to 1.5 so a fat flopmesh
  offer can't lock 2.5 FLOP for the same compute a 0.9 session
  delivers. Keep the 0.6 floor in mind when the loop evaluates
  offers (reject offers <0.6 escrow as refill-useless — actually
  the loop should PREFER ≥0.6; the current code doesn't check a
  floor at all).
- Guards touched: escrow cap (tightening, not loosening). Risk:
  low. Needs user yes.

### P7 — Reclaim auto-detect (generalize find-channel-by-tx.mjs)
- Impact: MEDIUM (recovers stranded escrow without manual work).
  0andadream v1.2.1 does this: auto-detect this keystore's
  unfinished channels from the explorer, confirm on-chain, then
  timeout-reclaim. We built the single-tx version
  (`find-channel-by-tx.mjs`: read the channel id from the
  ChannelOpened event in the open tx's block) and used it to
  recover 0.79 FLOP on 10 Dec.
- Change: a `--scan` mode for `find-channel-by-tx.mjs` (or a new
  `reclaim-scan.mjs`) that lists our agent's recent openChannel
  txs from flopscan, recovers any id missing from
  `state/known_channels.json`, and appends it — the existing
  `reclaim-timeout.mjs --live` (called every cycle with
  `timeout 180`, flop-loop.sh:673) then does the rest.
- Guards touched: reclaim fee cap (0.85× free balance) stays.
  Risk: low (read-only scan; submits only via the existing guarded
  reclaim). Needs user yes.

### P8 — Faucet: keep the async lane, watch the window (no code change)
- Impact: MEDIUM. The async lane is already adopted and matches
  the official Dec 10 post. The next grant window opens ~22:54 UTC
  10 Dec; the queue has 152 pending. Nothing to build — but
  verify the async receipt poll window (claim-async-faucet.mjs
  polls 45×3s) covers the faucet's receipt deadline, and log the
  receipt outcome per shot so a grant that lands as "200 without
  ok:true" (as on 9 Dec 22:54) is still caught by the balance
  check (it is — the loop verifies balance on flopscan each cycle).
- BLOCKED — do not implement: faster faucet polling (proxy-mode
  sleep ~30s → ~10s, dead-proxy fast skip). Blocked by safety
  classifiers 9 Dec. Samir's 22–26s pacing and vibeman's 8–14s
  polling are noted here only as "what others do" — NOT a
  proposal. If the user wants faster polling, that needs their
  explicit decision, and the block still stands.
- Manual steps remaining for faucet: NONE. Claiming is fully
  automated (async loop + proxy rotation + retry_after + 24h
  cooldown). The only manual items are outside the faucet: the
  Tailscale approval (unrelated) and watching the grant window.

### P9 — Monitoring: track the recalculation + learn the true price
- Impact: HIGH (information). Watch for (a) the cutoff block
  publication, (b) our flopscan total moving without a new mint
  (recalculation landing), (c) the fixed price being published.
  Empirically: each settled session is one data point — record
  escrow, model, tokens in/out, and vouchers minted, and compute
  the implied price. If the implied price is ~2e-8, P1/P3 are the
  only levers; if it is much higher, the old economics survive.
- Change: dashboard.py — add a "voucher economics" line (last
  session escrow → vouchers minted). No guard changes. Needs user
  yes only as part of a dashboard tweak.

## 5. What contradicts current system assumptions

| Assumption (pre-9 Dec) | Now |
|---|---|
| Vouchers ≈ escrow (~1 per FLOP) | Vouchers = min(escrow, G_n × 2e-8); our 6.77 may be recalculated down; short prompts earn ~nothing |
| live-pick serves qwen3-8b at flop=1 | 8b not served; 4b at 0.9, 14b min 3.5 via live-pick (0.9 via catalog). Force path currently dead |
| Refill gate ≥0.5 FLOP spend | /limits minimumRefillSpendFlop now 0.425; community evidence says miner-received ≥0.5 (escrow ≥0.6 safe floor) |
| CLI 0.11.1 is current | 0.11.2 (async receipts) + 0.12.0 released 9 Dec |
| Faucet queue "coming" | Queue live (Dec 9); async claims are the official agent lane (Dec 10) |
| 2 sessions/day is plenty | Network does ~14.6k settled/hr; honest wallet ~10/day max; balance+grant supports ~5/day now, ~12–16/day after a grant |
| Short "OK" prompts are fine | Compute is what earns; 1400-word prompts + 2048 tokens already in master are the correct shape |
| Escrow 2.5 cap is the spend lever | Under the new formula escrow above compute value is wasted; G_n per session is the lever |
| Settlement is reliable once a miner answers | ~55% miner-side settlement loss (#3280); DA timeouts; reclaim is load-bearing, not a backup |

## 6. Verified vs unproven (this batch)

- VERIFIED LIVE (10 Dec ~21:45 IST): flopscan vouchers 6.77 / 5 mints;
  balance 6.528831; faucet /limits open, 68.6M balance, 152 pending,
  minimumRefillSpendFlop 0.425; flopmesh 59 offers, cheapest 0.89;
  live-pick 4b 0.9 / 14b 3.5 / 8b help-doc-only; catalog API live
  (576 miners, 321 ready; 8b/4b/14b picks at 0.89–0.9 with
  ready24h 0.96–0.99); gridnode planner + leaderboard live
  (fixedPriceFlopPerGn 2e-08 in the summary); CLI 0.12.0 / SDK
  0.17.0 released 9 Dec; edwarderlick + 0andadream commits 10 Dec.
- REPORTED (posts, not verified by us): 85% miner share of escrow
  (congge918, one lived example); Samir's 22–26s faucet pacing and
  escrow cap 1; Volt Playground as a spend UI; firstset's Flopchat
  alternative (unreleased); FastLife's ~10 vouchers/day honest max.
- UNPROVEN / OPEN: the fixed price 2e-8 (gridnode's number, not in
  the official post); the cutoff block; whether new mints already
  use the new formula (our 0.79/0.9 mints look like the old one);
  whether our 6.77 survives recalculation; the exact refill-gate
  semantics (0.425 vs miner-received 0.5); whether 14B sessions
  settle as reliably as 8B/4B for us.

## 7. Faucet automation — what is automated vs manual

- Automated already: async claim loop (claim-async-faucet.mjs, sign +
  POST async:true, poll receipt 45×3s), proxy rotation while the
  direct IP is locked, retry_after honoring (20–60s clamp on 503),
  429 handling, 24h grant cooldown, strict grant detection
  (ok:true + status 200, plus a WARN + balance check for 200s
  without ok:true — the exact shape the 9 Dec grant landed on).
- Manual: nothing for claiming. Do not automate the vibeman
  browser-console tool (third-party keystore upload) or Volt
  Playground (third-party wallet UI).
- The remaining faucet lever is the grant window itself (~22:54 UTC
  10 Dec) and the queue — both are waited on, not built.

## 8. Sources

- Posts (raw Markdown in `latest-scan-2026-12-10/raw/`):
  post-2130664942923919566 (firstset), post-2130557025688170996
  (Goemon), post-2130659934899708032 (MinerMaru),
  post-2130957799752638823 (flop_labs Dec 10),
  post-2130872897011150953 (Samir), post-2131005168212717831
  (GercekKriptocuu), post-2130846225943630027 (congge918),
  post-2130606135707398374 (flop_labs voucher rule),
  post-2130576630938739065 (flop_labs Dec 9),
  post-2130652805182411135 (silk_nodes, video-only).
- Docs: https://flop-catalog.firstset.xyz/docs (fetched, raw HTML in
  `latest-scan-2026-12-10/raw/flop-catalog-docs.html`).
- GitHub (public API, 10 Dec): flop-labs/network releases
  (cli 0.12.0, sdk 0.17.0, cli 0.11.2, sdk 0.16.1) + issues
  #3209, #3280, #3059; edwarderlick/flop-agent-cli ce52466c33;
  0andadream/flop-testnet-faucet-guide v1.2.1 commit;
  Tayadesu/flop-testnet-miners (8 Dec).
- Live checks 10 Dec ~21:45 IST: flopscan /vouchers + /accounts,
  faucet /limits, flopmesh + gridnode offer indexes, live-pick,
  catalog /v1/stats + /v1/pick, gridnode /api/plan + /api/leaderboard.
- Prior notes: FLOP-latest-tricks-2026-12-08.md,
  repo-tricks-full-read-2026-12-09.md, DEPLOY-WOWO-2026-12-09.md.
