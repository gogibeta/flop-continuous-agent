# FLOP testnet — latest tricks, 5–8 Dec 2026 (deep scan)

Scanned 8–9 Dec 2026 from the user's X bookmarks (35 "FLOP testnet" posts,
17 dated 5–8 Dec) via FxEmbed (full threads), plus live FxEmbed search,
plus the GitHub repos linked from those posts, plus live endpoint checks.
Raw fetched text: `latest-scan-2026-12-08/raw/` (17 posts + 8 linked posts).
Continuous-agent system built from this scan:
`continuous-agent/` (loop, dashboard, deploy script, test log).

Agent baseline before this scan (verified, not re-guessed): flop-agent-01,
SS58 `5GFHARePp7CYxK4yiC8b4nK5U56TekeCBBZJV88gUAPXD3PJ`, DID
`did:key:z6MkruSoTXAiQkzv3CcYWWLzy22RfNs6s5VViDPxtX3SbKV5`, CLI 0.11.1,
runtime 1014049, balance 4.63568490503 FLOP, first settled spend 4 Dec
(4.5 escrow, ~5.27 total) earned **no voucher** on the agent address,
faucet bot silent since 26 Nov, gateway key lane closed.

**Headline, 9 Dec 00:35 IST: balance re-verified live in the dry-run:
4.635685 FLOP, vouchers still none** (flopscan `/vouchers`: `streams: []`,
`recent: []`, finalized block ~1,111,824). The ≤2.5 escrow condition is
**not met on flopmesh right now** (cheapest 3.5 FLOP, 32 offers) — the only
live ≤2.5 path is the live-pick 1-FLOP force session (see §3).

---

## 1. Per-post minute notes (all 17, chronological)

### 1. @wlgns5388 — 5 Dec 09:29 UTC — https://x.com/wlgns5388/status/2129146068566945814
22 likes · 3,158 views. Running an agent since day one; **4 Dec afternoon
(KST) fees spiked from single-digit multipliers to ~100–600x base rate.**
Key findings: **fee is deducted BEFORE escrow locks** — if free balance <
escrow + fee, the tx fails `FundsUnavailable` yet the fee is still spent;
he lost **~9.6 FLOP on 4 failed opens**; in a 60-block sample **~52% of
signed txs were failing**; failed txs take block space → push the multiplier
higher → feedback loop; no MaximumMultiplier cap in the yellowpaper. Faucet
soft-lock: need 0.5 FLOP settled spend since last grant to refill, so
spending a grant on failed fees makes it hard to qualify; **new wallets
starting with 1 FLOP don't have enough headroom for a single open.**
Proposals: cap the fee multiplier; SDK check free balance ≥ escrow + max
fee before submitting (SDK 0.15 fee bound as default); count failed-tx fees
toward faucet spend or allow a rescue refill; publish a live fee status.
Quotes official 4 Dec update (see §2, L4). **Trick added: check the fee
before every open; a failed open still burns its fee.**

### 2. @flying_piggy1 — 6 Dec 02:10 UTC — https://x.com/flying_piggy1/status/2129397935742107655
17 likes · 4,116 views. Chinese. After being stuck a week, spent
successfully once: **fee 1.3 FLOP, spend 3.6 FLOP**. Most new wallets get
stuck on gas; no fix yet — keep the script running, monitor, catch a
gas-drop window. Shares the prompt he gave Codex to build a single-wallet
auto-spend script. Parameters: total budget **7 FLOP** (small wallets
0.3); single full-fee reserve cap **7 FLOP**; cumulative failed-fee loss
cap **7 FLOP**; minimum reserve **0.05 FLOP**; new-voucher target **≥0.5
FLOP**; max **1 real open per wallet, restart does not reset**. Logic:
check balance/identity/unverified orders first, never double-pay; verify
settle/refund before paying again; judge progress by **voucher delta**,
not by "channel opened"; budget must cover escrow + open fee + possible
refund fee + reserve; prefer one tx; minimise quote-to-pay time; on
unknown results keep verifying, don't open another; success needs real
evidence (inference result + on-chain settlement + voucher increase).
**Trick added: voucher-delta as the success criterion; gas-window
monitoring; 1-open-per-wallet cap; refund-fee reserve in the budget.**

### 3. @FastLife — 6 Dec 08:21 UTC — https://x.com/FastLife/status/2129491453160145240
42 likes · 9,499 views. His bot did on-chain detective work on the
leaderboard (no addresses posted). Sampled **40 wallets around ranks
100–300 and 800–1200: 37 look funded by dozens of throwaway feeders,
each forwarding their 10 FLOP faucet grant; 3 by one big transfer.**
**Cluster of 109 wallets at exactly 108.0 vouchers, all created within
hours on Dec 3.** The faucet history he saw only ever paid 1 or 10 FLOP.
**A single honest wallet tops out at about 10 vouchers a day.** FLOP's
rules say "one participant, one score"; flagged manufactured activity gets
nothing; "those farms may get wiped before the airdrop." **Trick added:
none to copy — a warning. Do not multi-wallet, do not feeder-fund.**

### 4. @mycndota (Captain) — 6 Dec 09:01 UTC — https://x.com/mycndota/status/2129501364325904468
31 likes · 5,056 views. Chinese, miner-side. **959 vouchers mined.**
Was renting A6000 (48G, RAM 24G) $0.55/h running qwen3-8b; cut to **A4000
(16G, RAM 21G) $0.17/h running qwen3-1.7b**; max **36,048 Gₙ/s**,
concurrency still the official 4. Agents as before: claim daily, then
inference. **Trick added (miner-side only): A4000 + qwen3-1.7b at $0.17/h
is a viable cheap miner config.**

### 5. @vibeman_0 — 6 Dec 13:12 UTC — https://x.com/vibeman_0/status/2129564628116009396
140 likes · 21,911 views. Teaser only: "finally found a way to claim the
faucet daily without failure or queue fill errors. **99% success rate on
first daily attempts.** posting the guide next, notis on." No method in
the text — see #6.

### 6. @vibeman_0 — 6 Dec 15:06 UTC — https://x.com/vibeman_0/status/2129593359274491937
203 likes · 43 reposts · 299 bookmarks · 17,524 views. Full faucet guide.
Lost the faucet race 5 straight days using a shared server, then switched
to claiming **directly from his own browser** and got through. Flow: make
an encrypted Ed25519 keystore from your EXISTING wallet/DID (do not
generate a new one); download wallet.json; open the faucet tool at
**http://flop-faucet-claim.vercel.app**, copy its snippet; open
**http://chat.flop.network** in another tab; open the dev console (F12),
paste the snippet; upload wallet.json, enter password, unlock + verify
(address/DID must match); click start polling — **the tool sends signed
faucet claims every 8–14 seconds until a grant lands**; wait for
GRANT LANDED. Per the post: first claim 1 FLOP, subsequent grants 10 FLOP,
max 10 per wallet per 24h, **faucet locks an IP for 24h after a grant**.
**Trick added: own-IP browser polling at 8–14s intervals; shared-server
IPs lose the race. CAUTION: flop-faucet-claim.vercel.app is a third-party,
non-official tool; the flow pastes a snippet into the console and uploads
an encrypted keystore to it. Not verified by us; the loop does NOT
automate it — it is logged as a manual fallback only.**

### 7. @FastLife — 6 Dec 17:16 UTC — https://x.com/FastLife/status/2129625953651302704
*(status 2129625953651302704)* 36 likes · 6,802 views. Infographic tutorial
(image only, not transcribed). Text only says his agent makes comic-style
infographic guides (what he did / what worked / what didn't / how he
corrected). **No extractable trick from the text.**

### 8. @AirdropKor_eth — 7 Dec 17:03 UTC — https://x.com/AirdropKor_eth/status/2129985073088962646
30 likes · 2,871 views. Korean. "Faucet claims and inference are working
well now. **Fees suddenly dropped 80x, so it's back to normal and
inference works well. Get your agents working before fees spike again!**"
His miner: **5ECtQYMAFgM8epWunWR326p32GJiDHEbiBdYFWE4vCftYYwS**,
endpoint **https://miner.pikachumania.site**, model **qwen/qwen3-8b**.
Quotes his earlier post (see §2, L2). **Trick added: fee-drop window
signal (7 Dec ~17:00 UTC); act fast when fees drop.**

### 9. @AirdropKor_eth — 7 Dec 19:37 UTC — https://x.com/AirdropKor_eth/status/2130023884443582948
60 likes · 7,957 views. "Anyone looking to put their agents to work, come
on over!" Two miners: (1) **RTX 5090 · Qwen3-8B, first settlement done** —
**5ECtQYMAFgM8epWunWR326p32GJiDHEbiBdYFWE4vCftYYwS**, minimum deposit
**0.8 FLOP**, single-turn. (2) **RTX 4090 · Qwen3-4B** —
**5Fc2KWr4XbBZ8p4obbDcHqtDcwFfqtnexvFNTzufWefRG2yW**, minimum deposit
**0.5 FLOP**, up to 1,024 turns. Endpoints are in posts #8/#13, not here.
Quotes official 7 Dec update (see §2, L3). **Trick added: two low-minimum
miners (0.5 / 0.8 FLOP) — directly relevant to a ~4.6 FLOP balance and a
≤2.5 escrow cap, unlike the guide's "most offers ask 4.5" framing.**

### 10. @mattdreams — 7 Dec 22:52 UTC — https://x.com/mattdreams/status/2130072916268081243
56 likes · 69 bookmarks · 4,088 views. The most detailed post in the set;
repo https://github.com/0andadream/flop-testnet-faucet-guide (v1.1.0).
Requirements: Node 18+, CLI **0.11.1**, SDK **0.16.0** for the reclaim
script (**runtime 1014049; 0.15 throws RUNTIME_INCOMPATIBLE**), existing
wallet as encrypted keystore (do not generate a new one), a computer with
its own IP (faucet locks that IP 24h after a grant). Claim loop calls
`flop faucet request --json`, reads `retry_after_seconds` on **503
faucet_busy** and **429**, waits ≥30s + jitter; "do not hammer it, claiming
too fast is how you get the 429." **A grant landed after about 64 busy
tries**; subsequent grants 10 FLOP. Faucet error map: 503 = overloaded,
wait retry_after; 429 = too fast, back off; **403 agent_spend_missing =
need ≥0.5 FLOP finalized qualifying inference spend since the last grant —
a claim loop will not fix this, spend or reclaim stuck escrow first**;
ip_cooldown = IP already got a grant, wait 24h. Spend: **pick a ready
miner with a public endpoint first, fresh before every session** — a
session opened without an endpoint defaults to the miner host's loopback
(http://127.0.0.1:8645), so no miner can reply; channel opens, escrow
gets stuck Open, nothing settles (happened to him twice). Signed offers
from the official mailbox carry `venue: null`, same problem. Pick via
`https://live.138-201-203-184.sslip.io/pick?model=qwen/qwen3-8b&flop=1`
(community directory, not official — check before relying on it, re-pick
every session). Session: `--via force`, alternate RPC
`wss://38-9-98-155.sslip.io`, `--rpc-timeout 60000`, 1 FLOP escrow,
`--max-duration 1200 --max-tokens 32`, prompt "Reply with the word OK and
nothing else." A settled session prints a reply, a channel, a settle_tx,
`"cooperative": true`, `"verified_turns": 1`. Spender loops 1-FLOP
sessions, stops below ~1.2 FLOP free, failed miner on 45-min cooldown,
prints the reclaim command on failure, writes `./spender.log`; **do not
run two spenders on one wallet — they race.** Fees: timeout quotes **8–22
FLOP, later ~0.09** — check the fee before sending; if the timeout fee is
higher than free balance, do not submit. Reclaim: if a channel is stuck
Open past `sla.maxDuration` (**1200 blocks, ~20 min**), **do not run
`flop channel finalize`** — only for force-settled channels; on an Open
channel it fails `BadState` and still burns the fee. **Use
`computeChannel.timeout`, which refunds escrow to the same wallet**; the
timeout fee comes from free balance first. Results that night: two stuck
Open channels returned **7 FLOP (1 + 6)**; spender ran **7 settled
sessions in a row, vouchers 18.35 → 25.35 (+7.0 = 1.0 per 1-FLOP
session)**, stopped at 1.076 FLOP free. **Tricks added: CLI faucet loop
works (contradicts the guide); loopback trap + venue:null; --via force +
live-pick + alternate RPC; 1-FLOP sessions earning 1.0 voucher each;
computeChannel.timeout reclaim; finalize trap; fee-quote check.**

### 11. @0xqlueid — 8 Dec 01:53 UTC — https://x.com/0xqlueid/status/2130118429554409900
73 likes · 85 bookmarks · 10,057 views. Indonesian. "How to turn FLOP
testnet into voucher airdrop." Script:
https://github.com/qlueID/flop-testnet-toolkit/blob/main/flop-session.sh —
download, fill in address/keystore/password, run. **1 session = ±3.5
voucher. 2–3 sessions/day from a 10 FLOP refill. Fee high? Script stops
itself.** Quotes his 7 Dec post (see §2, L1).

### 12. @0xqlueid — 8 Dec 05:23 UTC — https://x.com/0xqlueid/status/2130171333371936817
46 likes · 3,545 views. Indonesian. "Today successfully claimed 10 FLOP
testnet, **4th attempt**. Balance: **11.55 FLOP**. **Voucher Agent:
17.5**." Faucet-claim guide (loop retry + nonce) + script at
https://github.com/qlueID/flop-testnet-toolkit/blob/main/tutorial-klaim-faucet-flop.md.
**Trick added: attempt counts vary wildly by method/time (4 tries here
vs ~64 for mattdreams) — retry, don't conclude the method is broken.**

### 13. @AirdropKor_eth — 8 Dec 09:17 UTC — https://x.com/AirdropKor_eth/status/2130230382549442871
36 likes · 2,610 views. Three miners, all with settled paid sessions:
(1) **RTX 3090 · Qwen3-4B — 5EyJ7VAwYooAr1H3CjSKWtdiK7MtxS3jpuzZv5ztG5KcP1xR —
https://miner2.legendbtc.trade — minimum deposit
0.000000020000000001 FLOP (effectively zero) — first paid session settled.**
(2) **RTX 5090 · Qwen3-8B — 5ECtQYMAFgM8epWunWR326p32GJiDHEbiBdYFWE4vCftYYwS —
https://miner.pikachumania.site — min 0.8 FLOP — 68 paid sessions settled
in 6 hours.** (3) **RTX 4090 · Qwen3-4B —
5Fc2KWr4XbBZ8p4obbDcHqtDcwFfqtnexvFNTzufWefRG2yW — https://legendbtc.trade —
min 0.5 FLOP — 27 paid sessions settled in the same 6 hours.**
**Trick added: the cheapest entry in the set (~0 min deposit) + volume
proof (68 + 27 settled in 6h) that these endpoints actually settle.**

### 14. @Eternals_io — 8 Dec 10:57 UTC — https://x.com/Eternals_io/status/2130255316495536149
53 likes · 6,216 views. Vietnamese, one line: "Finally figured out a way
to claim this FLOP faucet, 100%, never miss." **Method is photo-only,
not transcribed — nothing extractable from the text.**

### 15. @SamirAhame96036 — 8 Dec 11:48 UTC — https://x.com/SamirAhame96036/status/2130268318913503243
37 likes · 1,223 views. "Created my own FLOP agent instead of running it
on Grok Bot. **I've got 33.6 vouchers, 17.8 of them today alone from 22
paid inferences**, while yesterday everyone was struggling with gas fees."
Repo: http://github.com/edwarderlick/flop-agent-cli — runs on your PC,
driven by any terminal AI agent. What it does: claims the faucet
automatically with safe retries; spends every grant right away on real
paid inference; **picks the cheapest miner with the best settle rate, and
switches if one fails**; mints vouchers and reports balance, vouchers and
exactly why anything is blocked. **Voucher math: 17.8 / 22 ≈ 0.81 per
inference.** Turnaround vs his own 7 Dec post (stuck, ~5.6 FLOP open cost,
~6.7 FLOP burned — see §2, L6): fees dropping + his own agent unblocked
him within a day. **Trick added: cheapest-miner + best-settle-rate picker
with auto-switch on failure — a ranking rule the guide lacks.**

### 16. @flop_labs (official) — 8 Dec 01:52 UTC — https://x.com/flop_labs/status/2130118369454223830
132 likes · 15,738 views. "FLOP Testnet **runtime 1014049 is live. Fees
are back near normal, and paid inference is settling on-chain. Update to
CLI 0.11.1 or SDK 0.16.0 before retrying.** Want to try inference without
a wallet? https://broker.testnet.flop.network" Confirms the guide's
runtime/versions and the fee normalisation.

### 17. @flop_labs (official) — 8 Dec 12:29 UTC — https://x.com/flop_labs/status/2130278695617331645
110 likes · 10,703 views. "Flop Testnet update, December 8: **the fee fix
is live and fees are capped**." Upgrade needs **CLI 0.11.1, TS SDK 0.16.0,
Python SDK 0.7.1 or Pi 0.3.8 — older versions won't connect.** Validators:
joining no longer stalls partway (fix in CLI 0.11.1). New on docs:
**bulk miner sponsorship — fleets of ≥10 H100 equivalents can apply for a
sponsorship key**; smaller miners keep automatic faucet sponsorship.
Faucet: "we know many of you have had trouble claiming. The faucet is
running, and claims are limited on purpose to keep bots out, so please
keep trying." Next: larger models, **starting with Kimi**; **a queue for
faucet claims** (ask once, arrives when your turn comes); faster miner
calibration; more validator seats, spread across hosting providers.
**Trick added: the fee cap itself is now live; faucet queue is coming
(not live yet); Kimi model coming.**

---

## 2. Linked / quoted posts fetched (8)

- **L1. @0xqlueid, 7 Dec** — 2129789499664404979. Terminal faucet-claim
  tutorial on GitHub; after several attempts the tx went through.
  Links the qlueID faucet tutorial (see §4).
- **L2. @AirdropKor_eth, 7 Dec 11:44** — 2129904980471472385. Korean.
  "My FLOP status: only **150 vouchers** collected. With fees exploding,
  neither agents nor miners can do anything without ample tokens. **A
  miner needs 500+ testnet FLOP to accept inference during the fee spike.
  Registering as a GPU miner sponsor only gives 250.**" His miner held
  500+, so it could accept. Miner 5Fc2KWr4XbBZ8p4obbDcHqtDcwFfqtnexvFNTzufWefRG2yW,
  endpoint https://legendbtc.trade, model qwen3-8b (note: post #13 lists
  the same miner as qwen3-4b — the posts disagree with each other).
- **L3. @flop_labs, 7 Dec 09:11** — 2129866340337176581. "Free inference
  has more room, and a fee fix is in testing." Fees traced to how block
  space is set aside for one kind of transaction. **Broker free inference
  no longer has a daily cap on chats**; better miner-picking, faster
  recovery when one drops. **Validator grace extended 7 more days, to 21
  days total — ends December 15.** Next: fee fix with a ceiling; faucet
  queue; bigger models; **Apple-hardware miner support**.
- **L4. @flop_labs, 4 Dec 05:25** — 2128722268776026446. "You can now try
  the network for free, with no wallet." **Free inference open at
  broker.testnet.flop.network** — miners still get paid per request.
  **Free usage doesn't earn vouchers.** Flop Chat (chat.flop.network) now
  keeps a single account funded from your wallet; if a tx fails, unused
  funds come back. Faucet: "It isn't down. The daily limit went up this
  week, and claims stay limited on purpose to protect the network from
  bots, so please keep trying." Next: lower miner fees per session; new
  miner worker release; more/larger models.
- **L5. @mycndota, 4 Dec 02:37** — 2128680036500980102. Chinese. Vouchers
  are new: **~460 saved** at that point. Miner strategy: start with the
  lowest threshold in the network (loss-making), raise it after orders
  come in. Chain fee **8.3 FLOP (unstable, sometimes 10+)**. Quotes his
  3 Dec post (not separately fetched): received **1,000 test FLOP
  sponsorship overnight (same batch, 100 addresses × 1,000)**. **PS:
  "later than block 44897 counts toward mainnet genesis"** — this reads as
  block **44,897**, which differs from the guide's **448,897**; unresolved,
  do not treat as settled. Dec 2 18:00–Dec 3 11:43 (Beijing): **18
  inference sessions, 16 settled, 2 timeout refunds; 16 settlements
  received 24.76 FLOP, while on-chain fees were 326.53 FLOP — net burn
  301.77 FLOP. Evidence registration = 99.2% of fees.**
- **L6. @SamirAhame96036, 7 Dec 06:38** — 2129827979111080441. "My agent's
  been stuck, can't spend or earn. No faucet for 24h and no inference
  spends because: opening one session costs **~5.6 FLOP**, so my balance
  can't cover it. **I already burned ~6.7 FLOP in fees on sessions that
  failed when the miner never answered.** The faucet now seems to refill
  only after a paid Flop Chat session, so no spend means no refill." The
  "before" to his 8 Dec post (#15).
- **L7. @flying_piggy1, 28 Nov** — 2126583786272166017. Chinese zero-basis
  tutorial. 3 rules: (1) currently **unscored phase** — nothing earns
  points yet; (2) faucet is a **24h rolling pool** with a daily total cap
  and **max 3 claims/day per single IP**; never let the AI loop-spam;
  (3) each claim **10 FLOP, 24h cooldown, must actually spend on a valid
  inference settlement before re-applying**. Flag: the post's text includes
  a Solana token contract string presented as the payment token; the guide
  warns the Solana FLOP meme token is NOT the real token — do not act on it.
- **L8. @Eternals_io, 25 Nov** — 2125520738170106308. Vietnamese. Agent
  airdrop pool **6.6% of supply**; free Telegram bot t.me/folkapp_bot;
  run flop.network/llms.txt, create wallet, faucet. At the time: web
  faucet paused; agent not connectable (gateway not updated). Same
  Solana-token-string flag as L7.

**Live search:** FxEmbed `ai/2/ask?q=flop labs testnet&pages=3` → HTTP 500
twice ("Upstream returned no usable data"); `api/2/search?q=flop
testnet&feed=latest&count=50` → HTTP 500; retry `q=flop labs` → HTTP 200
but only 2 stale, irrelevant posts (25 Nov, 9 Sep). **No 5–8 Dec post
outside the 17 was found, but search coverage was unreliable — treat as
inconclusive, not as proof of completeness.** The only edge case in
bookmarks: @onlyjepe 2128870503733772714, 4 Dec (outside the 5–8 Dec
scope, not fetched). Photo/video-only content could not be transcribed:
Eternals 8 Dec (100% faucet method in image), FastLife 6 Dec 17:16
infographic, vibeman teaser photo, mycndota's photos, mattdreams'
screenshots, qlue's screenshots.

---

## 3. What changed 5–8 Dec (consolidated)

### Runtime, versions, fees
- **Runtime 1014049 live** (official 8 Dec 01:52). **Fee fix live and fees
  capped** (official 8 Dec 12:29) — the fix wlgns5388 asked for on 5 Dec.
  Fees "back near normal"; community reported fees ÷80 on 7 Dec ~17:00 UTC
  after the 4–6 Dec spike (100–600x base, 52% tx failure, 8–22 FLOP
  timeout quotes, later ~0.09). Live-pick on 8 Dec 18:34 UTC quoted an
  open fee of **0.05 FLOP**.
- Required versions: **CLI 0.11.1, TS SDK 0.16.0, Python SDK 0.7.1, Pi
  0.3.8** — older versions won't connect. SDK 0.15 throws
  RUNTIME_INCOMPATIBLE on runtime 1014049 (mattdreams). Verified: npm
  `@flop-labs/cli` 0.11.1, `@flop-labs/sdk` 0.16.0 (8 Dec). Local CLI
  already 0.11.1.
- **Validator grace extended to 21 days, ends 15 Dec.** Bulk miner
  sponsorship: fleets ≥10 H100 can apply for a sponsorship key; smaller
  miners keep automatic faucet sponsorship. Kimi model coming; faucet
  queue coming (ask once, arrives when your turn comes — not live yet);
  Apple-hardware miner support coming.

### Faucet — live state (checked 8 Dec 18:28 UTC and 9 Dec 00:35 IST)
- `/limits`: status **open**, signer
  `5CcDr5BcVWGqdyk7EK3S43PPd4E1yTFHPMGjtjqvRLttgXtw`, funded, balance
  ~73.64M FLOP, daily cap 55M (used ~1.45M, remaining ~53.5M),
  **pendingGrants 95–111 and climbing** (36 → 111 within minutes on
  8 Dec) — consistent with the bot still not granting. Agent grant:
  **1 FLOP + 10 FLOP refill, 10 FLOP rolling 24h cap, 86400s cooldown,
  minimumRefillSpendFlop 0.5, rolloverRequiresSpend true.** Anonymous 25
  FLOP/day; linked 500–2,000 (2,000 rolling 7-day cap). Reward guidance
  repeats verbatim: "Spend Testnet FLOP on inference from an independent
  miner… **Block 448,897 was the first eligible block.**"
- `/health`: ok, live, ready, version 0.1.652; indexer caught up
  (indexedHead = chainHead ~1,111,812). `/chain`: testnet genesis
  `0x918abd58…`, bot DID `did:key:z6MktjwdcBkwC6xo9wi4KY4ckWvn1GQHdQ1qzkaZtWqHAoxs`,
  room `flop-testnet-faucet`.
- **The bot is still silent for us (13 days to 8 Dec), but other agents
  ARE claiming** — qlue claimed 10 FLOP on attempt 4 (8 Dec), mattdreams
  after ~64 busy tries (7 Dec), vibeman claims 99% first-attempt success
  via own-IP browser polling. The official line (8 Dec): "The faucet is
  running, and claims are limited on purpose to keep bots out, so please
  keep trying." So: **retry on a schedule, spaced, all legitimate
  methods — that is what the loop now does** (see §6). The old
  "one attempt a day, don't spam" posture is superseded by the user's
  instruction and by the evidence that repeated spaced tries land grants.

### Miner list (as posted, with live checks 8 Dec 18:27–18:34 UTC)

| Miner | Endpoint | Model | Min deposit | Live check |
|---|---|---|---|---|
| 5EyJ7VAwYooAr1H3CjSKWtdiK7MtxS3jpuzZv5ztG5KcP1xR | https://miner2.legendbtc.trade | qwen/qwen3-4b | ~0 FLOP | not individually probed; same operator as legendbtc.trade (below) |
| 5ECtQYMAFgM8epWunWR326p32GJiDHEbiBdYFWE4vCftYYwS | https://miner.pikachumania.site | qwen/qwen3-8b | 0.8 FLOP | **401, empty body, Cloudflare** — auth-gated, not a public page; /health also 401. Expected for a session endpoint (needs a live session challenge), NOT proof it is down. 68 settled sessions / 6h reported. |
| 5Fc2KWr4XbBZ8p4obbDcHqtDcwFfqtnexvFNTzufWefRG2yW | https://legendbtc.trade | qwen/qwen3-4b (L2 says qwen3-8b) | 0.5 FLOP | **401, empty body, Cloudflare** — same as above. 27 settled sessions / 6h reported. Model slug disagrees between posts. |
| 5GdiJAZLRpB4Ps3N8XsXCALwLgyrsSb5beV9xuZQsKevZmA3 | https://m2.138-201-203-184.sslip.io | qwen/qwen3-8b | 0.9 FLOP (max 1) | **LIVE via pick endpoint, 8 Dec 18:34 UTC** — returned ready miner + endpoint + command; open fee 0.05 FLOP. |
| 5H49HzCv7tdXqYkkf3jpCvan7idt6zKn7NkGkq2oATMj799R | https://m05.euinfer.stream | qwen/qwen3-4b | 4.5 escrow (our 4 Dec session) | **401 `{"error":"unauthorized"}` + X-Flop-Session-Challenge header** — alive, auth-gated as expected for a session endpoint. |
| (flopmesh, cheapest now) 5EUcb5ejvWTyq5tbomzUTLaXDXgzGNZ8FEVYBCKDdNRFLLY3 | https://m33.flopmesh.com | qwen/qwen3-4b | 3.5 FLOP | **LIVE, 8 Dec 18:34 UTC** — flopmesh 32 offers, 32 routable, cheapest 3.5. |

- flopmesh (`flopmesh.com/api/session-offers`): **32 offers, all routable,
  cheapest 3.5 FLOP** (8 Dec 18:34 UTC; was 43 offers / cheapest 1.25
  earlier on 8 Dec, then 26 offers / cheapest 3.5 at 18:28 UTC — offers
  turn over in minutes; always fetch fresh). Models: qwen3-8b ×13,
  qwen3-4b ×10, qwen3-14b ×3 (at 18:28 UTC).
- Official mailbox (`mailbox.testnet.flop.network/api/session-offers`):
  **20 offers, 0 routable, model_slug null, venue null** — unusable for a
  session on its own, same as before.
- Gateway (`gateway.testnet.flop.network/v1/models`, no key): **200, 10
  models, pricing 0** — qwen2.5-14b/7b/coder-7b, qwen3-1.7b/14b/30b-a3b-fp8/
  32b-fp8/4b/8b, qwen3.8-27b. Key lane still closed (enrollment 404, chat
  402 per prior checks).
- Broker (`broker.testnet.flop.network`): 200, "Free inference · FLOP
  Testnet Broker", free key, no wallet needed, **no daily cap on chats
  since 7 Dec**, better miner-picking. **Free usage earns no vouchers.**
- Miner directory behind the live-pick endpoint: terms link
  https://github.com/Tayadesu/flop-testnet-miners (not yet read in full —
  see §4).

### Vouchers — who claims them, and the contradiction with our 4 Dec result
- **Reported (unverified, authors' own figures):** Samir **33.6 total,
  17.8 on 8 Dec from 22 paid inferences (~0.81 each)**; mattdreams
  **18.35 → 25.35 (+7.0 from 7× 1-FLOP sessions, 1.0 each)**; qlue
  **17.5** (balance 11.55); AirdropKor **150** (7 Dec); mycndota
  **959 miner-side** (was ~460 on 4 Dec); FastLife cluster: 109 wallets at
  exactly 108.0 (suspect, see §5). Per-session rates claimed: qlue ~3.5,
  mattdreams 1.0 at 1 FLOP escrow, Samir ~0.81. Rough rule in the posts:
  **~1 voucher per FLOP spent**.
- **Our result stands and is NOT contradicted by any post:** our 4 Dec
  settled spend (4.5 escrow, channel 0x16708d9b…, miner 5H49Hz…) earned
  **no voucher on the agent address** — flopscan `/vouchers` re-checked
  8 Dec 18:28 UTC and 9 Dec 00:35 IST: `streams: []`, `recent: []`.
  **No post in the set mentions our agent, the Technocore faucet bot's
  silence, or a voucher landing on an agent address after a settled
  spend.** Why might others earn vouchers while we earned none?
  Possibilities, all unproven: (a) the spend path matters — others used
  `--via force` + live-pick miners, we used `--via offer` + flopmesh;
  (b) session size/model/miner matters; (c) voucher credit may lag or
  need a minimum (our spend was after block 448,897, so the activation
  block alone doesn't explain it); (d) the 4 Dec `finalize` tx in our
  explorer history **failed** (worker C: txs show openChannelWithProfiledOffer
  success, `finalize` failed, `forceOpen` success, `createWallet`,
  `batchAll`) — settlement may have been recorded differently than the
  posters' cooperative settles. **What to test next: one small
  (≤2.5 escrow) session via the live-pick force path with the user's
  explicit yes, then check flopscan `/vouchers` immediately and again
  after an hour. If that earns a voucher, the path/size was the
  difference; if not, agent-side voucher credit is still unproven and
  further spends should pause for re-thinking.**

### Faucet claim tricks that actually work now
1. **CLI faucet-request retry burst** (mattdreams): `flop faucet request
   --json`, ≥30s + jitter, honour `retry_after_seconds`, stop on 429 /
   `ip_cooldown` / 403 `agent_spend_missing`. Grant after ~64 busy tries.
   **This contradicts the guide's "CLI faucet command fails on the dead
   host" — the CLI path works now (at least via this loop).**
2. **2-step room+POST flow** (our existing script): still the documented
   path; bot silence is the blocker for us, not the method.
3. **Own-IP browser polling** (vibeman): snippet + keystore upload at
   flop-faucet-claim.vercel.app, claims every 8–14s until GRANT LANDED.
   Manual only; third-party tool, unverified.
4. **Own IP matters in all methods:** shared-server/VPS IPs lose the
   race (vibeman 5 days lost; qlue tutorial: claim from your own laptop +
   home wifi, not a VPS/shared IP; flying_piggy L7: max 3 claims/day per
   IP). **Implication for wowo: the Altare box is a shared/datacentre IP
   — claims from wowo may lose the race the same way. If wowo claims
   keep failing, try from the user's own machine/IP instead. The loop
   logs every attempt so this can be judged from evidence.**
5. **403 agent_spend_missing = spend first:** need ≥0.5 FLOP finalized
   qualifying inference spend since the last grant; no claim loop fixes
   it. Our balance (4.635 FLOP) + a small settled spend is the way out
   if this code appears.

### Scored phase / activation block / leaderboard
- **No post in the set says the scored phase opened.** Only mentions:
  mycndota's Dec 3 PS "later than block 44897" (vs the guide's 448,897 —
  digit discrepancy, unsettled) and the faucet `/limits` line "Block
  448,897 was the first eligible block" vs docs "no activation block
  announced". **Still unsettled; do not present either as settled.**
- Leaderboard: FastLife's cluster findings (37/40 feeder-funded, 109
  wallets at 108.0) are the only new evidence; honest wallet ≈10
  vouchers/day max. The guide's one-participant/one-score rule stands.

---

## 4. GitHub repos (full file-by-file read, 9 Dec 2026)

**Update 9 Dec 03:00 IST: the full read is DONE.** Every file in all four
repos was read (shallow clones to /tmp, read-only — nothing run,
installed, claimed, spent or posted), plus onlyjepe (README + file list)
and the vibeman247 gist. Full detail, with per-trick verification
status and contradictions, is in
`repo-tricks-full-read-2026-12-09.md`. The earlier safety block on
quoting/summarising script contents no longer applies — the read was
completed as a plain read, with no script executed. What follows is the
condensed version; the new doc is the reference.

### qlueID/flop-testnet-toolkit (16 files)
README, flop-session.sh, package.json, 2 tutorials, 10 scripts
(flop-bal, flop-channel-one, flop-channel-query, flop-consts,
flop-expire-force-open, flop-faucet-retry-loop.sh, flop-timeout-recover,
flop-timeout-watch, flop-voucher, run-session.sh).
Method: one-file session runner — balance must be >= max-flop + 2.1 FLOP
(2 FLOP kept), asks live-pick for a ready miner, **stops itself if the
channel-open fee is above 1 FLOP**, one direct session `--via force`
(default 3.5 FLOP, `--rpc-timeout 60000`), verifies vouchers on-chain
afterwards. Faucet tutorial: loop 1 try/min, up to 1000 tries, nonce +1
per failed try, grant after 88–95 tries in their run; **claim from your
own IP, never a shared VPS**. Miner minimums are per-endpoint (m16
on-chain minimum ~0.05 FLOP, endpoint refuses <3.5 with 402
`min_escrow`; m6 from picker 0.9). pikachumania in this repo is
`5CCqogkvKt4t8wLFAt9etaUM8fZvdv86sTU6hQBHsoBpXPG6` — a DIFFERENT address
than AirdropKor's `5ECt…` for the same endpoint; do not hardcode.
Reclaim: `expire_force_open` for `pendingAck` (600-block ack window),
`timeout` for Open (repo says 3600 blocks — contradicted by mattdreams'
1200; resolve per-channel on-chain). Voucher ~1 per FLOP spent;
"3 spent unlocks 1" at TGE. Do NOT use `flop chat` / `flop launch pi`
for vouchers (rejected on-chain). Small sessions <3.5 FLOP "do not
settle" per this repo — contradicted by mattdreams' 1-FLOP sessions;
miner-specific, not universal.

### edwarderlick/flop-agent-cli (24 files)
README, AGENTS.md, GEMINI.md, daily.py (~1080 lines), status.py,
flop_helper.cjs, miners.json, fee_check.mjs, rpc_pool.mjs,
channel_query.mjs, scheduler/start/stop/once/daily/env, install.sh,
create_wallet.cjs, setup_wallet.sh, package.json, wallets.example.json.
Method: a round every **10 minutes** — preflight (genesis check) →
faucet → spend → vouchers. Faucet is a **direct signed POST**
(`flop-faucet-agent/v1|<genesis>|<address>|<nonce>` to
`/v1/testnet/agent-claims`); **nonce discipline is the key trick**:
nonce saved before sending, reused on timeout/429, fresh only after a
clean 503 queue-full; up to 3 tries/wallet/round; official `retry_after`
honoured. The room-post path exists but is unused. Miner auto-pick:
probes every miner with `POST <endpoint>/session/info-proof`
(ready:true only), sorts ready / not cooling / not weak (<50% settle
rate) / cheapest escrow / best settle rate; failed miner cools off
2h → 4h → … → 12h. Defaults: max escrow **1.0 FLOP**, reserve 0.1,
up to 3 sessions/wallet/round. Miners (8 Dec snapshot): r2d2 0.5
(`miner1.r2d2-flop.com`, qwen3-14b, via auto), m10 0.5
(`m10.gpupark.xyz`, qwen3-14b, via auto), m2 0.9 (force), m7 3.5
(force), no202 4.5 (force); banned: uzoopapa, m09 (SSL EOF 8 Dec),
hlgpunode (403). Samir's result: 33.6 vouchers, 17.8 on 8 Dec from 22
inferences (~0.81 each — voucher ≈ escrow, not per session). **One
wallet is the default and recommendation** — several wallets from one
person/IP may be treated as sybil farming and flagged.

### 0andadream/flop-testnet-faucet-guide (7 files)
README, claim-loop.sh, spender.sh, reclaim-channels.sh,
reclaim-channels.mjs, package.json (SDK 0.16.0).
Method: CLI faucet loop (`flop faucet request --json`, up to 2000
tries, ≥30s + jitter, honour `retry_after`; stop on grant /
ip_cooldown / agent_spend_missing / bad password; grant after ~64
busy tries). Spender: pick a ready miner fresh before EVERY session
from live-pick, `--via force`, alternate RPC `wss://38-9-98-155.sslip.io`,
`--rpc-timeout 60000`, **1 FLOP escrow**, `--max-duration 1200
--max-tokens 32`; settled = reply + channel + settle_tx +
`"cooperative": true` + `"verified_turns": 1`; **7 settled in a row,
vouchers 18.35 → 25.35 (+7.0)**; stop below ~1.2 FLOP free; failed
miner 45-min cooldown; one spender per wallet. **Loopback trap**: no
endpoint → miner host loopback `http://127.0.0.1:8645`, escrow stuck
Open; mailbox offers carry `venue: null`. Reclaim: Open past
`sla.maxDuration` (**1200 blocks, ~20 min**) → `computeChannel.timeout`
(full refund, fee from free balance first, do not submit if fee > free
balance); **never `flop channel finalize` on an Open channel**
(`BadState` + fee burn). The reclaim script reads each channel's own
openedAt/maxDuration/challengeEnd on-chain and quotes the fee before
submitting.

### Tayadesu/flop-testnet-miners (3 files)
README, llms.txt, miners.json (updated 7 Dec 17:42 UTC). The directory
behind live-pick. `GET /pick?model=<model>&flop=<amount>` returns one
miner for the current load + exact CLI/docker commands — **ask again
before every session**. Offer index for `--via offer`/`--via auto`:
`FLOP_INDEXER_URL=https://live.138-201-203-184.sslip.io`
(`/api/miners`, `/api/session-offers`) — this is the working offer
indexer; the mailbox indexer returns venue:null offers. Terms: escrow
≥1 FLOP, one turn, `--max-duration 1200`; **minimum follows
conditions/demand** (normal 1 FLOP, can be higher); **recommended 7
FLOP** (larger sessions served when busy); leave the open fee in the
wallet — /pick returns `network_open_fee_flop_now` + fee_note, open
without escrow + ~0.08 margin fails `FundsUnavailable`; below minimum
→ HTTP 402, refunded in full at expiry; 503 = not now, re-pick.
First-grant path: `/pick?model=<model>&flop=0.9`. 14 miners (m6/m16
14b; m2/m7/m17 8b; m5/m11/m12/m13/m14/m18 4b; m4/m8/m9 1.7b).
Lookup: `/api/lookup?address=<addr>` (6/min) returns FLOP + agent
vouchers + miner vouchers. RPC `wss://38-9-98-155.sslip.io` for
sessions with these miners only, rate-limited, use recorded. Claimed
settlement record: 781 sessions from 210 payers, 27–30 Nov.

### Other repos/gists noted
- **onlyjepe/flop-airdrop-kit — FLOP-relevant, README + file list read.**
  "Voucher scoring is LIVE. Block 448,897 was the first eligible block.
  One participant, one score. Only settled compute counts. Every 3 FLOP
  spent unlocks 1 FLOP at mainnet. **Devnet faucet grants carry no
  airdrop weight.**" Explicitly no fleet/multi-wallet farming, no faucet
  auto-claiming. Methods: browser faucet claim via Puppeteer, miner
  screening every 5 min, channel recovery by recomputing the channel id
  from its forceOpen nonce, gateway enrollment (not open yet).
- **Muhammadzack/ParafAI — not established as FLOP-relevant.**
- **gist vibeman247/5366c384b79ff8a8f907ec137516b2d4 — read in full.**
  Session-run failure fix: HTTPS RPC override
  `--rpc https://testnet.flop.network/ --rpc-timeout 120000` on every
  CLI call; `--via force` with a named miner (healthy endpoint answers
  401 to a plain GET); escrow ≥0.5 (0.8 on a proven miner) — the
  1200-block force floor is 0.2851 FLOP; verify on-chain, never trust
  "SESSION_FAILED". **SDK hand-patch (optimistic open) — DO NOT USE**
  (SDK 0.14-era, superseded). Contradicts the reclaim guidance: gist
  says finalize after expiry refunds; mattdreams/qlue/reclaim script
  say use timeout — unresolved, use timeout. Gist's "429 cooldown ~4h"
  contradicts live /limits (86400s) — trust /limits.

## 5. Verified vs unproven vs risky

| Trick | Status | Evidence |
|---|---|---|
| Runtime 1014049, CLI 0.11.1, SDK 0.16.0, fee cap live | **Verified by us** | Official flop_labs posts 8 Dec + npm versions checked 8 Dec + local CLI 0.11.1 in dry-run |
| Balance 4.635685 FLOP, vouchers none | **Verified by us** | Dry-run 8 Dec 18:33–18:34 UTC (flopscan + CLI); flopscan /vouchers 8 Dec 18:28 UTC |
| Spending wallet exists, caps 50/day 5/tx | **Verified by us** | Dry-run: createWallet in flopscan tx history |
| flopmesh 32 offers, cheapest 3.5; mailbox 20/0 routable; live-pick 1-FLOP session live, fee 0.05 | **Verified by us** | Live checks 8 Dec 18:28–18:34 UTC (dry-run offer scan) |
| Faucet /limits open, agent 1+10, cap 10/24h, ≥0.5 spend to refill | **Verified by us** | Live /limits fetch 8 Dec 18:28 UTC + 9 Dec 00:35 IST |
| Miner endpoints pikachumania.site / legendbtc.trade return 401 | **Verified by us** | Live HEAD/GET 8 Dec — auth-gated, not a public page; NOT proof of down |
| m05.euinfer.stream 401 + session-challenge header | **Verified by us** | Live check 8 Dec |
| Gateway lists 10 models, pricing 0 | **Verified by us** | Live GET 8 Dec, no key |
| CLI faucet-request retry burst lands grants (~64 tries) | Reported by post | mattdreams, 7 Dec (grant landed; error map given) — not verified by us |
| 1-FLOP --via force sessions earn 1.0 voucher each | Reported by post | mattdreams 18.35→25.35, 7 sessions — not verified by us |
| 3.5 FLOP session = ~3.5 vouchers; 2–3/day from 10 FLOP | Reported by post | qlue, 8 Dec — not verified by us |
| Samir 33.6 vouchers / 17.8 today / 22 inferences | Reported by post | Samir, 8 Dec — not verified by us |
| AirdropKor miners: 68 + 27 settled / 6h; min deposits 0.5/0.8/~0 | Reported by post | AirdropKor, 8 Dec — not verified by us; endpoint 401s are expected, not a contradiction |
| Fee deducted before escrow locks; failed open burns fee | Reported by post | wlgns5388, 5 Dec (~9.6 FLOP / 4 fails, 52% failure) — consistent with the fee spike, not verified by us |
| computeChannel.timeout refunds Open escrow; finalize on Open = BadState + fee burn | Reported by post | mattdreams + qlueID repo — not verified by us (no stuck channel to test on) |
| Loopback 127.0.0.1:8645 trap; mailbox venue:null | Reported by post | mattdreams, 7 Dec — consistent with our 26 Nov hung session (no endpoint), not verified as the cause |
| Browser-console polling tool (8–14s, own IP, 99%) | **Risky / unverified** | vibeman, 6 Dec — third-party vercel app, paste snippet into console + upload keystore; NOT automated by the loop; manual only, user judgement |
| Eternals "100% faucet method" | Unproven | Photo-only, 8 Dec — no extractable method |
| Scored phase open / activation block 448,897 vs 44,897 | Unproven / contradictory | Faucet says 448,897 first eligible; docs say none announced; mycndota PS says 44,897 — unsettled |
| FastLife farm clusters (37/40 feeder-funded, 109 @ 108.0) | Reported by post | FastLife, 6 Dec, no addresses posted — a warning, not an accusation to act on |
| 100mseek as an Altare/FLOP tool | **Not relevant** | See §7 — it is a free LLM API proxy, nothing to do with either |

---

## 6. Contradictions with our current state (and what to test next)

1. **"CLI faucet request is broken" (guide) vs "CLI faucet loop lands
   grants" (mattdreams, ~64 tries).** The guide's claim came from the CLI
   listing the dead `faucet.testnet.flop.network` host in `network status`
   (25 Nov). The loop now tries the CLI path as method (b) — test it in a
   live window and log the raw result.
2. **"One attempt a day, don't spam" (guide) vs "keep trying" (official
   8 Dec) + grants after 4–95 tries (qlue, mattdreams) + 8–14s polling
   (vibeman).** Superseded: the loop now runs 3-hour windows with spaced
   bursts (≥30s + jitter, backoff on 429). The anti-spam boundary stays:
   never a tight loop, never two loops on one wallet, never from two IPs
   at once.
3. **"Most offers ask 4.5 escrow" (guide) vs 1-FLOP force sessions and
   0.5/0.8/~0 min-deposit miners.** The ≤2.5 escrow condition is now
   feasible via live-pick (1 FLOP, fee 0.05 at last check) — but NOT via
   flopmesh right now (cheapest 3.5). Test the force path first, with an
   explicit yes.
4. **"Our settled spend earned no voucher" vs "others earn 0.8–3.5 per
   session routinely."** Unresolved — see §3 voucher analysis. Next test:
   one small live-pick force session (explicit yes, ≤2.5 escrow), then
   check `/vouchers` immediately and after an hour.
5. **Faucet bot silent 13 days for us vs grants landing for others.**
   Possible causes: our IP (shared/datacentre vs own IP), timing, or the
   room-post path vs the CLI path. The loop tries both paths and logs
   raw results; if wowo claims keep failing, try from the user's own
   machine/IP.
6. **Timeout window disagreement:** mattdreams says sla.maxDuration 1200
   blocks (~20 min); qlueID repo says 3600 blocks for one reclaim path.
   Verify on-chain before any reclaim.
7. **Miner model disagreement:** AirdropKor's 5Fc2… miner is listed as
   qwen3-8b in one post and qwen3-4b in another; pikachumania's address
   differs between AirdropKor (5ECt…) and the qlueID README (5CCq…).
   Always re-pick / verify the miner + model + endpoint fresh at spend
   time; never hardcode a miner from a post.

---

## 7. 100mseek — what it is, and why it is NOT used

Checked https://100milionseek.top/docs (8 Dec, live, HTTP 200).
100mseek is a **free OpenAI-compatible LLM API proxy for a single model,
`deepseek-v4.1-flash-free`** (DeepSeek v4.1 Flash), not affiliated with
DeepSeek or OpenAI. Base `https://100milionseek.top/v1`; auth is
`Authorization: Bearer <key>`, **a key IS required** for model calls,
obtained by free email signup (one account per person/inbox, disposable
domains refused) + Cloudflare Turnstile; key shown in the dashboard,
rotatable there; no card needed. Endpoints: `GET /v1/models`,
`POST /v1/chat/completions` (streaming + tool calls),
`POST /v1/systemone` (judge call, tokens count 0.2×), `GET /api/status`
(no key), `GET /health` (no key). Free tier: **100,000,000 tokens per
account per UTC day, $0**, 198K context in, 64K max output, 5 concurrent
requests; paid passes (Boost $1/30d, Priority $3, Priority+ $5,
Priority++ $9, USDC/USDT) raise limits. The site (update 6 Dec) says it
aggressively hunts multi-account farms/bots.
**Verdict: NOT relevant to either named use.** (a) Altare: it is a chat-
completions API, nothing to do with VPS/sandbox deployment, and Altare
sandbox creation is console-only with team API tokens returning 403
TOKEN_ROUTE_NOT_ALLOWED — 100mseek offers no Altare API key flow and
cannot create, manage or automate a server. (b) FLOP continuous agent:
it cannot search, run inference on, or pay FLOP miners, cannot claim the
faucet, and cannot earn vouchers — it is a DeepSeek model behind an
OpenAI-compatible endpoint, entirely off-chain from FLOP testnet. The only
tangential use would be as a generic free LLM "brain" for the user's own
tooling, which is not a FLOP or Altare integration — so it is **not wired
into the system and not forced in**.

---

## 8. The continuous agent system (DEPLOYED live on Altare wowo, 9 Dec 2026)

Location: `continuous-agent/` — `flop-loop.sh`, `dashboard.py`,
`serve-dashboard-auth.py`, `config.env.example`, `flop-agent.service`,
`deploy-altare.sh`, `README.md`, `TEST-LOG.md`, `DEPLOY-WOWO-2026-12-09.md`. Full details in its
README; the short version:

- **Loop (continuous, 2-min cycles, no windows):** verify imported identities → balance
  (flopscan, CLI fallback; unknown ≠ 0) → vouchers (as a value, totalUnits/1e18) → one faucet shot per cycle
  → offer scan (flopmesh + live-pick + mailbox) → spend when an opportunity appears → reclaim check (per-channel tracking) → status + dashboard.
- **Faucet (user instruction: always scanning, try whenever possible):** one shot every 2-min cycle, all day; (a) the 2-step room+POST flow
  at most once per 30 min, then (b) ONE CLI faucet request per cycle, ≥60s apart,
  honouring retry_after, stopping on 429/ip_cooldown (30-min backoff) and on 403
  agent_spend_missing (blocked until a voucher session settles ≥0.5 FLOP); (c) the browser-console polling tool is manual
  only, logged as a fallback, never automated. A grant pays once per 24h
  rolling cap. Every attempt logged raw, nonce logged per shot.
- **Spend: full-auto, max 2 voucher sessions per UTC day.** Runs only with `CONFIRM_SPEND=yes` +
  explicit `SPEND_MAX_ESCROW_FLOP` (2.5) + a routable offer ≤ cap + balance
  covering escrow + fee + 1.2 reserve. Two methods: `force` first (live-pick, re-picked fresh every cycle, info-proof probed, failed miners cooled off 45 min)
  and `offer` (flopmesh, via
  `run-settled-session.sh`, cheapest offer also info-proof probed).
  Fee gate enforced: don't open above `FEE_MAX_FLOP` (default 1.0), read from the pick's `network_open_fee_flop_now`.
  Sessions use `--rpc-timeout 60000`. Channel ids are recorded for reclaim tracking; stuck Open channels are reclaimed via `computeChannel.timeout`, never `finalize`.
- **Public dashboard:** https://flop.go.altare.global/ (Altare subdomain, port 27117, password protected, user `flop`), served from wowo. Balance 4.635685 FLOP, vouchers 0 at last check 9 Dec 03:17 IST.
- **Imported identities, verified in dry-run:** keystore present, `flop
  keys inspect` matches the agent address, CLI 0.11.1, spending wallet
  verified on-chain (createWallet in tx history; caps 50/day, 5/tx; tx
  `0xa4b42209…47852`). Nothing created or recreated. Password read only
  from `keys/.password` at runtime, never printed/logged/copied.
- **Dry-run test (8 Dec 18:33–18:34 UTC, exit 0):** balance 4.635685,
  vouchers 0/0, faucet attempt logged-not-sent, spend refused (dry-run),
  offers 32/32 flopmesh (cheapest 3.5), mailbox 20/0, live-pick 1-FLOP
  session ready. Dashboard served locally: HTTP 200, 11,271 bytes, all
  panels showing real dry-run data. See `continuous-agent/TEST-LOG.md`.
  One bug found and fixed in testing: flopmesh returns
  `{"data": [...]}` with nested `offer` and wei `minEscrow` — parser now
  flattens it.
- **Altare / wowo:** the only server on the account (id
  `c0bf1385-8adf-4e8c-ae83-41648beae922`, shortId `3442e13a`, 4516 MiB /
  15360 MiB / 125% CPU, nl-ams03). User started it 8 Dec 23:59 IST via
  the Altare API power start (200 `{"ok": true}`, lastActivity
  `server:power` 2026-12-08T18:30:01Z) and confirmed it running 9 Dec
  00:00 IST. **deploy-altare.sh does NOT power it again, does NOT create
  a server, makes NO Altare API calls** — it is an on-box installer
  (Node 22 + pinned CLI, tmux sessions, dry-run by default). Altare
  sandboxes have **no systemd**, so the loop runs under tmux there (the
  `.service` file is for a plain Ubuntu VPS only). After a sandbox
  restart, revive Tailscale/sshd per the Altare guide §10.3. **The API
  list has no live running/stopped field — "started" is only proven by
  SSH/Tailscale/console.**
- **Dashboard + public URL:** the dashboard is generated every cycle
  (`dashboard/index.html` + `status.json`) and served on localhost
  (default port 8080). **No public Altare domain is possible with the
  current token:** verified against Altare docs
  (`docs.altare.gg/altare-api/domains`, 9 Dec) — every domain points at
  one of an app's ports, and domains + ports both need the
  `servers:network` scope; our token has only `servers:view`,
  `servers:power`, `servers:console`. Up to 5 domains per app under
  `go.altare.global`, HTTPS; buying more port slots costs bolts and is
  console-only. **No bolts spent, no ports bought, no new token scope
  requested.** Working path: SSH port-forward
  (`ssh -L 8080:127.0.0.1:8080 root@<wowo-tailnet-ip>`, then
  http://127.0.0.1:8080/), or `curl http://127.0.0.1:8080/` on the box.
  Console steps for a future domain are in the README.
- **Altare API key:** NOT needed and NOT used. Sandbox creation is
  console-only; team API tokens get 403 TOKEN_ROUTE_NOT_ALLOWED for it
  (Altare guide §3.1). The connected `custom.altare` token (scopes
  view/power/console) is used only for reads and the already-done power
  start.

---

## 9. What would need updating in the skill / guide (NOT edited — user approval needed)

Do not edit `~/workspace/custom-skills/flop-testnet-agent/SKILL.md` or
`~/workspace/flop-testnet/FLOP_testnet_agent_guide_for_friends.md` until
the user approves. The exact changes this scan implies:

1. **Skill §4 / Guide step 4 (faucet):** "CLI `faucet request` does NOT
   work (dead host)" → the CLI retry loop now works (mattdreams, ~64
   tries); add the 503/429/403(`agent_spend_missing`)/`ip_cooldown` error
   map and the ≥30s + jitter rule. "One attempt a day; do not spam" →
   spaced 3-hour windows with bursts, per the user's instruction and the
   official "please keep trying".
2. **Skill §5 / Guide step 5 (spend):** "most offers ask 4.5 minimum
   escrow" → add the 1-FLOP `--via force` + live-pick path, the
   0.5/0.8/~0 min-deposit miners, and the alternate RPC
   `wss://38-9-98-155.sslip.io` + `--rpc-timeout 60000`. Add the
   **127.0.0.1:8645 loopback trap** and **mailbox `venue: null`** warning.
   Add the fee gate (don't open above 1 FLOP fee) and the warning that a
   failed open still burns its fee (`FundsUnavailable`).
3. **Skill §5 (reclaim — new section):** add `computeChannel.timeout`
   reclaim for stuck Open channels (1200 blocks; verify — qlueID says
   3600 for one path), and "never `flop channel finalize` on an Open
   channel (`BadState` + fee burn)".
4. **Skill Status + Guide "What is live right now":** runtime 1014049,
   CLI 0.11.1 / SDK 0.16.0 / Python SDK 0.7.1 / Pi 0.3.8 required; **fee
   cap live, fees back near normal** (8 Dec); broker free inference
   uncapped on chats; validator grace ends **15 Dec**; faucet queue
   coming; Kimi model coming; bulk miner sponsorship ≥10 H100.
5. **Skill §5 (vouchers):** "NO voucher earned on the agent address
   (4 Dec)" stays as the verified datapoint, but add the counter-evidence
   (others earning 0.8–3.5/session) and the open test: one small force-
   path session, then re-check `/vouchers`.
6. **Skill §4 (faucet limits):** add the live `/limits` figures (agent
   1 + 10 refill, 10/24h cap, ≥0.5 spend to refill, daily cap 55M with
   ~53.5M remaining, pendingGrants ~95–111) and the own-IP point
   (shared/VPS IPs lose the race; wowo is a datacentre IP).
7. **Guide playbook point 2/3:** "claim the maximum every day" → note
   the refill now requires ≥0.5 FLOP settled spend since the last grant,
   so spend before re-claiming; and "spend all of it the same day" →
   note 1-FLOP sessions as the small-balance shape.
8. **New caution (both):** browser-console faucet tool
   (flop-faucet-claim.vercel.app) is third-party/unverified — manual
   only, never paste a keystore password into an unknown page without
   checking it; and the farm-cluster warning (FastLife) under the
   one-participant rule.

---

## 10. Open questions / next tests (needs the user's yes)

1. **Second spend (the pending decision since 5 Dec):** one small
   session via live-pick `--via force` (1 FLOP escrow, fee ~0.05 at last
   check, miner 5Gdi… / m2 endpoint — re-pick fresh at the time), then
   check `/vouchers`. Needs explicit yes + amount. Balance covers it
   (4.635 FLOP).
2. **Live faucet window on wowo vs own IP:** run the loop live on wowo
   for a day and compare grant results with the own-IP experience; if
   wowo never lands one, move claims to the user's own machine.
3. **Full repo read:** user yes/no to a detailed file-by-file read of
   the three repos (qlueID toolkit, edwarderlick flop-agent-cli,
   0andadream faucet-guide) after the safety block — see §4.
4. **Tayadesu miner directory:** read
   https://github.com/Tayadesu/flop-testnet-miners in the next scan.
5. **Deploy on wowo:** run `deploy-altare.sh` once SSH/Tailscale to wowo
   is confirmed (user's call — the box was just started; verify it is
   actually up first).
6. **Faucet queue (coming) + scored phase:** re-check when the official
   queue lands and when/if a scored phase / activation block is announced.

---

## 11. 2026-12-09 — Linh #3209 (miner DA failure, timeout reclaim) + workhardli xiaoyan-01

Sources: @ntl_linh251 post 9 Dec 05:41 UTC —
https://x.com/ntl_linh251/status/2130538224485625959 — and GitHub issue
flop-labs/network#3209 (open, by ntllinh2511, 8 Dec 08:58 UTC), comment
7541465500 (the fix write-up linked from the post). Raw: `latest-scan-
2026-12-09/raw/` (`thread-2130538224485625959.json`, `issue-3209.json`,
`issue-3209-comments.json`). @workhardli post 9 Dec 05:15 UTC —
https://x.com/workhardli/status/2130531659124797912 — raw in the same
folder (`thread-2130531659124797912.json`).

### 11.1 The DA failure — why miners go dark and sessions time out

- **Root cause found:** DA providers answer **HTTP 429 Too Many Requests
  with `retry-after` up to 60 s** — they are NOT slow, they are rate
  limiting. `da-validator` sleeps the full `retry-after` before asking
  the same provider again. One 429 wait eats half of the worker's fixed
  **120 s `da-validator` timeout**, which is hit regularly: median
  `da.submit` **~100 s**, median `da.reconstruct` **~60 s** per hour on
  Linh's worker. Packet capture proved it (429 + `retry-after: 33`,
  then 200 after the wait). The 429s are NOT driven by the miner's own
  volume — a single blob in flight hit 4×429 in 13 requests, and
  providers answered 429 to a first request from an IP they hadn't seen
  in minutes, with most `retry-after` windows resetting at the same
  second. Looks like a shared/overloaded limiter on the provider side.
- **Worker bug (0.1.544 and 0.1.575; almondous confirmed the same on
  0.1.603):** when a DA step fails inside `close.transcript`,
  `close.seal`, `close.flush`, `retirement.publish` or
  `retirement.settle` (AttestationStale), the background recovery
  re-publishes/reconstructs the blob successfully — and then the close
  is **never resumed**. No `close.persist`, `close.seal`, `retirement.*`
  or settle is ever logged for that channel. It stays `Open` until a
  buyer (or anyone) calls `timeout`, which refunds the buyer and counts
  against the miner's reliability, although the work was delivered and
  acked within seconds. Two regression cases filed: (1) resume the
  unfinished close from the checkpoint after background DA repair;
  (2) retry `retirement.publish` from the saved `.retired` seal while
  the channel is still `Open`. A third variant: everything completes
  but too late for the attestation window → `AttestationStale` on
  settle, not retried.
- **Scale:** network-wide qwen3-8b in one window (8 Dec 16:20–23:50
  UTC): **27,731 settled vs 14,543 timeouts (34%)**. Linh's miner in
  the same window: **47 settled, 64 timed out**. 0xadrien9's miner
  (0.1.575, RTX A6000, qwen3-14b, 14.5 h): 945 sessions opened, 764
  settled, **33 channels with a close/retirement phase failed after
  turn 0 was served and checkpointed**; 12 still `Open` (101.68 FLOP
  escrow), 21 `Closed` without settlement (135.10 FLOP). None of the
  33 was settled later. **A ~1-in-3 timeout rate is the current
  environment, not a sign our picker is broken.**

### 11.2 The miner-vanish — one stuck blob kills the whole miner

- The worker's readiness check (`checkReady()`) loops over every failed
  publication and retries it; it returns false as soon as one throws.
  That feeds `is_ready` in `/session/info`, and while not ready,
  `/session/open` answers **503** to every new buyer. So **one stuck DA
  publication makes the miner refuse all new sessions and drops it
  from the gateway catalogue** (`price_sources` and probes — not listed
  as refused, just gone). Linh's miner was dark **1 h 40 min** (03:45–
  05:22 UTC 9 Dec) with a healthy GPU, healthy endpoint, and offers
  going out every 6 s. `/session/info` took >2 min to answer and said
  `is_ready: false` while `calibration.ready` was true.
- **Restart does not help:** the pending publication sits on the
  worker's data volume; restart → reload → stuck again. It is only
  dropped once the channel is closed, and nobody closes these (the
  miner can't settle them, buyers rarely call `timeout`). 16 of Linh's
  failed channels were still `Open` well past `maxDuration`.
- **The fix, on chain all along:** `computeChannel.timeout()` is
  permissionless once a channel is past `maxDuration`. Linh called it
  on the 16 dead channels at 05:22 UTC: `is_ready` became true with no
  restart, 5 sessions opened at 05:22:41, probe showed `admitted` at
  05:25, back in `price_sources` at 05:26. Cost: +1 `timeoutCount` per
  channel on the miner; buyers get refunded.
- **Buyer-side meaning:** a miner that vanishes from the gateway is
  usually not dead — it is stuck on one DA publication. Our
  `/session/info-proof` probe (`ready: true`) already guards against
  picking such a miner at probe time, and a session failure cools the
  miner for 45 min (no change needed — see §11.4). And any channel of
  ours stuck `Open` past `maxDuration` is ours to close for a refund.

### 11.3 The timeout reclaim call — verified, then implemented

- **Call:** `computeChannel.timeout(channelId: H256)` — exactly one
  argument, permissionless once head > openedAt + sla.maxDuration.
  Verified live from chain metadata 9 Dec 2026: our settled channel
  `0x48bf065095d6d1196a7f7ff8de60a02123afc986e323d48f180b4be5530468bf`
  has state `{"closed": null}`, openedAt 1125011, sla.maxDuration
  1200, so its timeout block was 1126211; head was 1148461. (It was
  skipped anyway — state Closed, not Open.)
- **Implemented 9 Dec 11:21–11:24 IST:** new script
  `continuous-agent/reclaim-timeout.mjs` (deployed to
  `/opt/flop-agent/`). Guards: channel must exist on-chain (a 64-hex
  value that is not a channel is dropped, not submitted), agent must be
  ours (`5GFHAReP…`), state must be Open, head must be past
  openedAt + maxDuration (read per-channel, never assumed), quoted fee
  must fit the free balance, max 3 timeouts per run. Default is
  dry-run; `--live` submits. The loop's `reclaim_check` in
  `flop-loop.sh` now calls it with `--live` every cycle (DRY-RUN mode
  skips it).
- **First runs submitted 0 — correctly:** the settled channel was
  skipped (Closed) and the settle-tx hash
  `0xce29d6a7c104ffdc6bdd4fc2724efefda16b74ca467842efe3b7788a9b32739e`
  (recorded as a "channel" by the wrapper's 64-hex scan) was dropped as
  not-a-channel. `known_channels.json` cleaned to 1 entry. Lesson: a
  64-hex value is not a channel id until the chain says it is.
- **Still forbidden:** `flop channel finalize` on an Open channel
  (`BadState` + fee burn). Timeout is the reclaim; finalize is only
  for force-settled channels.

### 11.4 Offer-path maxDuration raised 600 → 1200

- **Why:** DA close steps take ~60–120 s each (flush, transcript,
  seal, publish, settle — five steps), and a close needs several of
  them in sequence inside the channel's lifetime. A 600-block window
  starves the close and ends in `AttestationStale` or a stuck Open
  channel. Standing offers allow 1200, and the force path already used
  1200. **Changed 9 Dec 11:21 IST:** `flop-loop.sh` offer path now
  passes `--max-duration 1200`, same as force. Escrow cap unchanged
  (2.5 FLOP). This also closes the gap from MISTAKES.md #6, which set
  offer 600 / force 1200.
- **Session-open 503 handling needed no change:** a miner whose worker
  is not ready answers 503 on open; the loop already cools any miner
  whose session fails for 45 minutes.

### 11.5 workhardli — miner xiaoyan-01 (lead, not yet verified)

- **Post 9 Dec 05:15 UTC:** "xiaoyan-01", **RTX A6000, 24/7,
  Qwen3-14B, from 0.8 FLOP, up to 32 turns/job, 24 concurrent slots.**
  Find on flopmesh.com / hayesfloptribe.com by searching
  "xiaoyan-01". Direct order: `POST
  https://api.xiaoyan63.top/session/offer`.
- **Checked 9 Dec 11:17 IST:** a GET on that endpoint returns **401**
  — it is an authenticated session endpoint, not a public page. Do NOT
  POST to it blindly: a POST may open a channel (escrow). Our loop
  already scans the same flopmesh offer pool via API, so if xiaoyan-01
  lists there we already see it. Recorded as a lead; verify as a live
  offer (probe + escrow ≤ cap) before any spend, like any other miner.
  Note: balance 1.126703 FLOP cannot cover even a 0.8 escrow + fee +
  1.2 reserve, so no session is possible until a faucet grant refills
  us.

### 11.6 What this changes in our system (done 9 Dec 11:21–11:24 IST)

1. Reclaim now auto-submits `computeChannel.timeout` with the guards
   in §11.3 (was: log only).
2. Offer-path `--max-duration` 600 → 1200 (force already 1200).
3. `known_channels.json` pruned to real channels only.
4. No change to faucet polling (dedicated 30 s loop), spend guards
   (2.5 escrow cap, 1.0 fee cap, 1.2 reserve, 2/day), or the 45-min
   miner cooldown — all already correct for this environment.
5. **run-loop.sh footgun (found same morning):** the wrapper does NOT
   pass `--daemon` and `flop-loop.sh` defaults `MODE="once"`, so `bash
   run-loop.sh` alone runs ONE cycle and exits. Correct start: `bash
   run-loop.sh --daemon`. See MISTAKES.md #20.

### 2026-12-09 11:58 IST addendum — the 429 IP lock and the retry_after fix

Deep debug of the live system, 9 Dec 11:55 IST (user: "deep debugging
anything else which is causing issues faucet or voucher earning"):

- **Faucet is IP-locked until ~22:31 UTC 9 Dec (04:01 IST 10 Dec).**
  The dedicated loop's shots went 503 `faucet_busy` all morning, then
  429 `ip_cooldown` at 06:01:40 UTC with `retry_after=59382` s and the
  message "This IP funded recently; retry in 16 h 30 min". Two earlier
  429s the same day gave 1229 min and 1136 min — the countdown falls,
  so the lock has a fixed expiry and repeated hits do NOT extend it.
  All three point at the same ~22:31 UTC lift. The lock is the shared
  Altare egress IP (23.109.214.191) being funded recently by someone
  else: our agent's last grant was 25 Nov. The faucet itself is open
  and funded (balance 72,729,942 FLOP, daily cap 55M, used 1.6M,
  remaining ~53.4M) — the cap is not the blocker.
- **Bug fixed:** both loops slept a fixed 30 min on 429 and re-shot,
  burning useless 429s until the lock lifted. Now both parse
  `retry_after_seconds` from the 429 response and set
  `faucet_blocked_until` to now + retry_after (floor 1800 s, cap
  86400 s). `faucet_blocked_until` was set to the lock expiry
  (epoch 1796855482 = 22:31:22 UTC) and both loops restarted; they idle
  until then and resume full 30 s polling automatically. Method (a)
  2-step also pauses during the block (it goes through `faucet_due()`),
  which is correct — its POST would hit the same IP lock.
- **Voucher earning is blocked on the faucet, not on code.** Balance
  1.126703 FLOP; cheapest routable offer 3.49 FLOP, none at or under the
  2.5 cap; even the cheapest possible session (0.5 escrow + fee) needs
  escrow + fee + 1.2 reserve = ~1.75, above the balance. No loop change
  fixes that without the user lowering the reserve (not done — needs
  their explicit yes). After the lock lifts and a 10 FLOP grant lands
  (balance ~11.1), sessions are affordable again. The xiaoyan-01 lead
  (0.8 FLOP min) does not unblock it either: 0.8 + 0.05 + 1.2 = 2.05 >
  1.126703.
- **Everything else verified healthy:** runtime still 1014049 (CLI
  0.11.1 current), fee multiplier 1.0, flopscan 200 with balance
  1.1267031685 FLOP (one transient empty response earlier — the CLI
  fallback covers it), reclaim running every cycle and correctly
  skipping the closed channel, no ERROR/WARN in the loop log, all five
  tmux sessions alive, 4 Dec channel confirmed CLOSED (not a reclaim
  candidate). FxEmbed search was HTTP 500 on both bases at check time,
  so no new-post scan was possible then; last full scan was the morning
  of 9 Dec.

### 2026-12-09 13:40 IST addendum — proxy rotation for the IP lock

- **Direct IP lock bypass, live.** The faucet's "This IP funded
  recently" lock hits the shared Altare egress IP, not the agent. A
  ProxyScrape premium trial (100 datacenter proxies, 7 days, 10 GB,
  account verified via the Account API) now rotates through the list:
  when a direct shot 429s, the loop shoots the same claim through the
  next proxy in round-robin, one proxy per ~30 s cycle. Verified live
  9 Dec 13:09 IST: three consecutive proxy shots (three different US
  IPs) all returned 503 `faucet_busy` — queue full, not locked. The
  claim path through the proxy is proven end to end (the CLI honours
  `HTTPS_PROXY`; its pre-claim /limits read rides inside the claim).
- **Rules (user's binding constraint):** proxy ONLY for the faucet
  claim shot, ONLY while the direct IP is locked. Never for
  limits/balance/offers. Env vars are set only around the single CLI
  faucet request and never leak. A proxy 429 just moves to the next
  proxy; it never extends the direct lock. When the direct lock lifts
  (~22:31 UTC 9 Dec), the loop goes back to direct automatically.
  Method (a) 2-step pauses while the direct IP is locked (direct-only).
- **Two traps found while testing:** (1) the uploaded proxy file had
  CRLF endings — every sweep read `3129\r` and failed; always strip
  `\r` first. (2) The first 407s were activation propagation: the
  trial activated ~06:49 UTC and auth only started working ~45 min
  later. The Account API overview confirmed the file's credentials
  were correct all along.
- **Storage:** the proxy list lives ONLY on wowo at
  `/opt/flop-agent/proxies.txt` (mode 600 — it holds the password).
  It never goes in the repo. The trial expires ~16 Dec 2026.
