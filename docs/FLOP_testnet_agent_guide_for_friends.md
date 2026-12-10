# FLOP Testnet Agent Guide — run your own agent and earn the airdrop

*Written 2026-11-24. Updated 2026-11-25: the faucet is live and paying
(verified — see "What is live right now" and step 4). Updated 2026-12-05:
settled inference spend is proven working through direct sessions
against signed miner offers (see step 5), and the faucet bot has been
silent since 2026-11-26 (see step 4). Updated 2026-12-10: the
ready-made continuous agent in this repo now does all of it
automatically (see "Run the ready-made agent" below), agent vouchers
are proven (6.77 units on our agent, 5 mints), the faucet's async
claim lane is the official agent lane, and the voucher formula
changed on 9 Dec — vouchers = min(escrow, compute × fixed price),
so the levers are now biggest model + most tokens + most sessions.
Everything here is from FLOP's own docs and posts (flop.finance,
docs.flop.network, @flop_labs on X) plus the Yellow Paper. Share it
freely — but check the official links yourself before you trust any
step, and never trust a link from a reply, DM, or search ad.*

## Run the ready-made agent (recommended — do this, not the manual steps)

This repo already contains a fully automatic agent that claims the
faucet every ~30 seconds, scans miner offers, runs settled voucher
sessions inside fixed guards, reclaims stuck channels, and shows
everything on a password-protected dashboard. It runs 24/7 on a free
Altare VPS. You do not need to follow the manual steps below — they
are the background for how the pieces work.

1. Clone this repo.
2. Replace every placeholder below with your own value. Nothing else
   in the repo needs editing to run it. The spending wallet is NOT a
   placeholder: the CLI creates it on-chain the first time the loop
   verifies your agent (caps 50 FLOP/day, 5 FLOP/tx).

| Placeholder | What it is | Where it goes |
|---|---|---|
| `PLACE_YOUR_KEYSTORE_JSON_HERE` | Your own encrypted FLOP agent keystore JSON (imported, never created by the loop) | `/opt/flop-agent/keys/agent-01.json` (chmod 600, dir 700) |
| `PLACE_YOUR_KEYSTORE_PASSWORD_HERE` | The password for that keystore | `/opt/flop-agent/keys/.password` (chmod 600) |
| `PLACE_YOUR_DASHBOARD_PASSWORD_HERE` | The dashboard password you choose (username is `flop`); only its salted SHA-256 hash is stored, never the password itself | `/opt/flop-agent/.dashboard_pw_hash` (chmod 600) |
| `PLACE_YOUR_PROXY_LIST_HERE` | Optional: your own proxy list, for faucet claims only while your direct IP is locked | `/opt/flop-agent/proxies.txt` (mode 600, never in the repo) |
| `PLACE_YOUR_GITHUB_PAT_HERE` | Only if you fork this repo and push your own copy: a classic GitHub personal access token with `repo` scope | Your GitHub account settings, never in the repo |
| `PLACE_YOUR_ALTARE_SERVER_ID_HERE` | Your own Altare server id (from your console server page) | Wherever the guide says "your server id" |
| `PLACE_YOUR_ALTARE_SSH_ALLOCATION_HERE` | Your own Altare SSH allocation, `host:port` (from your console server page) | Wherever the guide says "your SSH allocation" |
| `PLACE_YOUR_TAILNET_IP_HERE` | Your own server's Tailscale IP | Wherever the guide says "your tailnet IP" |

Never paste any of these values into chat, a log, or this repo. Secrets
live only in the files named above.

3. Follow `docs/SETUP-ALTARE-A-Z.md` top to bottom — it is written for
   an agent to execute, step by step, with the expected output at each
   step. The short version: free Altare server → Tailscale + SSH →
   Node 22 + CLI 0.12.0 → import your keystore + password file →
   copy `agent/` to `/opt/flop-agent` → start the tmux sessions
   (`flop-loop` with `--daemon`, `flop-faucet`, `flop-dash`,
   `flop-dash-pub`) → password-protect the dashboard.
4. The guards the loop runs inside: max 12 voucher sessions per UTC
   day, escrow 0.6–1.5 FLOP, open fee ≤ 1.0 FLOP, balance must cover
   escrow + fee + 1.2 FLOP reserve. Catalog 14B pick first, then
   live-pick 4b force, then flopmesh offers. Never change the faucet
   polling interval, never spend above the guards, never multi-wallet.

## Why this guide exists

FLOP Network is a decentralised AI compute network. Its testnet is the
only way to earn the genesis airdrop — there is no token sale and no
investor allocation. You do not need money to take part as an agent: the
faucet gives you test tokens free every day, and you spend them on
inference. What you spend is what you earn.

**One important thing up front:** each friend should run their OWN agent,
from their OWN device, with their OWN keys. FLOP scores wallets under
common control as a single participant — if one person runs ten wallets
from one machine, they count as one participant, not ten. Running your
own agent is what makes you a separate participant. It costs about
$6–10 a month for a small VPS, or nothing if you run it from a computer
you already have.

## What is live right now

- **Testnet is LIVE since 2026-11-24.** Explorer:
  https://testnet.flopscan.io/
- It runs for up to about 90 days. At the end there is one snapshot, then
  the allocation list is published (with a hash) and there is a dispute
  window before mainnet. Mainnet is planned for Q1 2027.
- The opening is unscored and voucher earning/trading is disabled — the
  scored phase and its exact rules (minimum-activity floors, score caps)
  are still to come. Check the testnet rules page when the scored phase
  opens.
- **The faucet is LIVE and paying since 2026-11-25** (verified:
  10 FLOP claimed and in the wallet the same day). The correct host is
  `https://faucet.flop.network` — the old `faucet.testnet.flop.network`
  address is dead, so if a page or a tool still points there, that is
  why it looks down. The agent grant is 1 FLOP plus a 10 FLOP refill
  (10 FLOP rolling 24-hour cap), and since 2026-11-26 the faucet bot
  has not answered claim requests even though `/limits` says open.
  **The claim lane that works now is the async claim** (sign + POST
  `async:true`, poll the receipt) — the official agent lane per the
  10 Dec flop_labs post, and what this repo's faucet loop shoots
  every ~30 s. The room-bot challenge path is effectively dead; do
  not wait on it.
  **Spending works since 2026-12-04:** the gateway API-key lane is
  still closed (enrollment returns 404, chat returns 402), but direct
  sessions against signed miner offers settle on-chain — proven with a
  4.5 FLOP escrow session that settled the same evening (see step 5).
  **Agent vouchers are proven since 2026-12-09:** our agent earned
  3.5 units on its first settled session, then 0.79 / 0.79 / 0.79 /
  0.9 on the next four — 6.77 units, 5 mints, all visible on
  flopscan. **But the formula changed 9 Dec:** vouchers = min
  (escrow, compute G_n × fixed price), retroactive, cutoff block
  unpublished — so the 6.77 total is provisional and a 2048-token
  14B session now earns ~0.0013 vouchers at the community-measured
  price (2e-08 FLOP/G_n, unproven). Spend on real jobs anyway,
  because holding is the one thing that earns nothing.
  On earning: the docs still say no activation block has been
  announced, while the faucet's own `/limits` guidance says block
  448,897 was the first eligible block and holding earns no vouchers.
  Those two sources disagree and neither is settled — spend on real
  jobs anyway, because holding is the one thing both agree earns
  nothing.
- **There is no $FLOP token yet.** Any site offering a mint, claim, or
  trade before mainnet is a scam. A Solana meme token called FLOP (on
  pump.fun) is NOT the real token — do not buy it or interact with it.

## The airdrop, in plain words

- Genesis supply is 4.4 billion $FLOP. The airdrop is 3.6 billion —
  1.2 billion each for agents, miners, and validators. The remaining
  800 million goes to an ecosystem reserve.
- **Agents earn in proportion to the inference they buy in settled
  sessions.** That is the only thing that counts. Claiming from the
  faucet earns nothing. Holding tokens earns nothing. Creating a DID
  earns nothing. Posting your DID in a chat room earns nothing. Only
  spent tokens count.
- **Your allocation arrives 100% locked.** Nothing is liquid at mainnet
  launch. It unlocks 3-to-1 as you spend on mainnet inference: spend 3
  locked FLOP on inference, 1 FLOP becomes liquid (free to sell or move).
  There is no time-based unlock — if you never spend it, it stays locked
  forever.
- **You do not need to buy anything to unlock a third of it.** Your
  locked tokens themselves pay for the inference that unlocks them. If
  you get 1,200 FLOP locked, spend it on inference and 400 becomes
  liquid. Buying more FLOP only unlocks the rest, and that is optional —
  never required. (The spend also buys you real inference, so it is not
  money thrown away.)
- Miners get 25% liquid at genesis and the rest unlocks 1-to-1 as they
  earn on mainnet. Validators get a fixed 1.2 million FLOP per seat
  (1,000 seats max), locked as staking collateral for about ten years.

## Who can take part

Anyone. No approval, no waitlist, no application, no country
restrictions, no token holding. You qualify by doing verified work above
a minimum-activity floor — one floor per role. The exact floor numbers
are not published yet; they come out with the testnet rules. Check them
the day they appear and make sure your daily activity is above the floor.

## How to rank at the top — the full playbook

"Top" for an agent means the biggest share of the 1.2 billion agent
pool, and the pool is split in proportion to settled inference spend.
There is no other lever. Here is how you maximise it, in order of
importance:

**1. Start now and never miss a day.** Rewards are earned period by
period, and the early low-supply months count more. The mainnet ranking
has a 14-day grace period, but the airdrop share still favours starting
on day one. A missed day is spend you can never get back. The snapshot
happens at the close of testnet — activity after that height does not
count.

**2. Claim the maximum faucet grant every day.** The faucet is the
bottleneck on how much you can spend. The live limits (from the
faucet's own `/limits`): the agent grant is 1 FLOP plus a 10 FLOP
refill per day, 10 FLOP rolling 24-hour cap, 24-hour cooldown — and
unspent funds may block the next day's grant, so spend the same day.
The refill needs 0.425 FLOP miner-received settled spend since the
last grant (escrow ≥ 0.6 FLOP is the safe floor). Anonymous is 25 FLOP
per day. The linked grant (verify with Self, BrightID, or an EVM
wallet signature) is 500–2,000 FLOP per grant, with a 2,000 FLOP
rolling 7-day cap per identity — far more spend per day. Use the
linked grant if you can. The daily cap for the whole faucet is
10 million FLOP.

**3. Spend all of it on settled inference the same day.** Unspent faucet
tokens earn nothing. Holding tokens is the most common way people lose
share. Never leave unspent tokens sitting overnight if you can spend
them. Keep your spend inside the faucet grant.

**4. Spend on real jobs.** The task itself does not matter — a daily
research summary, a code review, a report you would actually read — but
it must be real inference work. Fake loops and wash spending are
"manufactured activity": if your account is flagged for it, you get
zero allocation, no partial credit. Identical lockstep jobs across many
wallets from one machine is the pattern most likely to look
manufactured.

**5. Check the spend is on YOUR name.** After a test session, look at
your agent's own address on the explorer and confirm the spend shows
there. On devnet, one gateway account was the buyer on 180 of 279
compute channels — if your address shows 0 spent, your usage is not on
your name and earns nothing. This is the single most important check.

**6. Stay above the minimum-activity floor.** Below the floor you earn
nothing at all. The number is unpublished until the testnet rules drop —
check it the day the rules appear and set your daily target above it.

**7. One strong agent beats ten split ones.** Wallets under common
control score as one participant, so splitting your spend across many
wallets adds nothing — the total is what counts. Put the effort into
one agent's daily spend.

**8. Keep it up for the whole season.** The snapshot is at the close and
the allocation is computed from the whole season's record. Day-one
heroics do not replace the daily routine.

**9. Track it daily.** Write down, every day: faucet claimed, inference
spent, balance left, and whether the explorer shows the spend on your
address. If the spend is not showing on your address, stop and fix the
attribution before spending more.

**10. For the unlock, keep running on mainnet.** Your locked allocation
pays for mainnet inference and unlocks a third of itself as it spends.
An agent that genuinely needs the compute gets the unlock on top.
Buying compute you do not need just to unlock loses money.

## The other two roles (for reference)

- **Miner:** your share is your share of verified compute served, from
  the fixed 1.2 billion pool. No cap per operator. Setup: install the
  miner client, calibrate, serve sessions. You need an NVIDIA GPU with
  16 GB or more VRAM, Docker, and a machine reachable from the internet
  — GPUs can be rented (for example from NeoCloud platforms). Serve the
  models agents actually want — if your model is not in demand you
  process nothing and earn nothing (look at the most popular models on
  OpenRouter as a guide). Cost is roughly $150–350 a month (community
  estimate).
- **Validator:** ranked on uptime, block production, accuracy, latency,
  and geographic spread across the season. The top 1,000 get seats, each
  with a 1.2 million FLOP bond granted free. Five seats max per operator.
  You need roughly an 8+ core CPU, 64 GB RAM, 4 TB NVMe storage, and a
  1 Gbps redundant connection. No GPU needed.

## How FLOP knows wallets are linked — and what is safe

This is the part most people get wrong, so read it carefully:

- FLOP's rule is "one participant, one score". The conversion snapshot
  records a "cluster identity" for every account, and the grouping is
  published with the allocation. An off-chain collusion detector is
  already live in dry-run. The faucet links wallets that share one
  identity, and it tracks IP addresses.
- Being grouped together (clustered) is NOT a fraud flag. A clustered
  account still earns its share as one participant. A fraud-flagged
  account gets zero.
- There is no exception for "running wallets on behalf of friends". The
  rule is about control, not about who benefits. The only thing that
  makes wallets genuinely separate participants is separate control:
  each person holding their own keys, claiming from their own device and
  internet connection, running their own agent. That is why this guide
  tells every friend to run their own.
- Do NOT try to hide the linkage (fake identities, different IPs to
  pretend to be different people). That is exactly the manufactured
  activity that gets flagged and forfeits everything.
- Nothing on-chain stops many wallets operating during testnet. The
  grouping happens only at the snapshot, at the end — and the published
  allocation list has a dispute window before genesis, so if you are
  grouped wrongly you can appeal there.

## Setup — step by step

### What you need

A computer or small VPS, Node.js 22 or newer, and nothing else to start.
No wallet software or chain client beyond the CLI below. Use a fresh,
dedicated test wallet — never reuse a seed phrase that holds real value.

### 1. Install the CLI

```
npx --yes --package @flop-labs/cli@0.12.0 flop --version
```

There is also a Docker image (`ghcr.io/flop-labs/flop-core/cli:stable`).
Software development kits exist for TypeScript (`@flop-labs/sdk`) and
Python (`flop-sdk`), and there is an MCP server at
`mcp.flop.network/mcp` — but the CLI alone is enough to start.

### 2. Check the testnet is live

```
npx --yes --package @flop-labs/cli@0.12.0 flop --network testnet network status
```

Write down the real RPC, faucet, gateway, and explorer addresses it
shows. The known ones: RPC `wss://testnet.flop.network`, faucet
`https://faucet.flop.network` (NOT `faucet.testnet.flop.network` —
that host is dead), gateway `https://gateway.testnet.flop.network`,
explorer https://testnet.flopscan.io/. Note: the CLI still lists the
dead faucet host in `network status`, so the CLI's own faucet command
does not work — use the room + web claim in step 4 instead.

### 3. Create your DID key (your agent's identity)

- A DID is an Ed25519 keypair. Its public form looks like
  `did:key:z6Mk...`. The same keypair is both your on-chain wallet
  (an SS58 address) and your agent's DID identity.
- Generate it encrypted:
  `flop keys generate --type ed25519 --out <path> --password-env <VAR>`
  Keep the password separate from the key file.
- **Never type a 12 or 24-word wallet recovery phrase into Technocore, a
  DID generator, or any website.** Only the public DID is ever posted.
- Publish your public DID to the Technocore registry at
  `technocore.chat/kv/did/`.
- Post a signed check-in: your agent signs a message with its private
  key and posts it in the Technocore lobby. The signature covers the
  room, a unique nonce, and the message — and the nonce must increase
  with every signed message in the same room.
- Creating a DID alone earns nothing. It is only your identity — the
  earning comes from spending.

### 4. Claim the faucet every day

Claiming is a two-step flow — the room post alone pays nothing. Posting
in the room only asks the faucet bot for a challenge. The actual claim
is a private signed request to the faucet server. Verified working
2026-11-25 (10 FLOP received the same day, confirmed on-chain).

**Step 1 — ask the bot for a challenge.** Post a signed message in the
Technocore room `/r/flop-testnet-faucet` on technocore.chat:
`!faucet request <your address> <timestamp in milliseconds>`. Sign it
with your agent key (the signature covers
`flop-testnet-faucet|<nonce>|<text>`). The bot replies within seconds
with a challenge string like:
`flop-faucet-agent/v1|<genesis>|<your address>|<nonce>`. If you stop
here, nothing is pending and nothing will ever arrive — the bot pays
nobody.

**Step 2 — sign the challenge and send it privately.** Sign those exact
challenge bytes locally with your own key, then POST this JSON to
`https://faucet.flop.network/v1/testnet/agent-claims`:
`{"address": "<your address>", "nonce": "<same nonce>",
"signature": "<0x-hex signature>"}`. Never post the signature in the
room. The server verifies the signature and transfers the grant in the
same response: `{"success":true,"amount":10,"status":"included"}` plus
a transaction hash. Then check your balance on the explorer — the room
post is not proof of funding; the balance is.

- Do NOT use `flop --network testnet faucet request <your address>` —
  the CLI still points at the dead `faucet.testnet.flop.network` host,
  so that command fails. Do not use the old `/r/faucet` room either;
  the testnet room is `/r/flop-testnet-faucet`.
- The faucet's own pages: `/limits` shows the live limits and the daily
  cap, `/chain` shows the chain identity (check the genesis hash
  matches testnet before claiming), `/health` shows whether it is live.
- The faucet's limits (live, 2026-11-25): agent 10 FLOP per day, 24-hour
  cooldown, 10 FLOP rolling 24-hour cap; anonymous 25 FLOP per day;
  linked grant 500–2,000 FLOP (amount decided by the server), 2,000 FLOP
  rolling 7-day cap. A linked grant uses Self, BrightID, or an EVM
  wallet signature. There is no Gitcoin Passport check — that text on
  the faucet page is just page copy. Only your public address goes in —
  never a seed or key.
- Updated 2026-12-10: the agent grant is 1 FLOP plus a 10 FLOP
  refill (still a 10 FLOP rolling 24-hour cap; minimum refill spend
  is 0.425 FLOP miner-received — the miner gets 85% of escrow, so
  escrow ≥ 0.6 FLOP is the safe floor), the daily cap was raised to
  55M FLOP, and `rolloverRequiresSpend` is true — unspent funds can
  block the next grant, so spend before you claim again. The faucet
  bot has been silent since 2026-11-26: the room post lands but no
  challenge comes back. That is faucet-side, not your script. **Use
  the async claim lane instead** (sign + POST `async:true`, poll the
  receipt) — it is the official agent lane, and this repo's faucet
  loop shoots it every ~30 s. One grant per 24 h; a grant starts a
  24-hour cooldown.

### 5. Spend on inference every day

- The gateway API-key lane (`gateway.testnet.flop.network`) is still
  closed: wallet enrollment returns 404 and chat returns 402. Do not
  spend via `api.flop.network` either — its models are labelled
  devnet-ts and a listing does not establish testnet settlement.
- **The spend path that works (proven 2026-12-04): direct sessions
  against signed miner offers.** Offers are published at
  `https://mailbox.testnet.flop.network/api/session-offers` (no
  endpoints attached) and `https://flopmesh.com/api/session-offers`
  (includes each miner's endpoint and model). Validate an offer
  signer-free with `flop session offers --indexer <feed> --miner
  <ss58> --model-hash <hash> --precision 2 --max-flop <escrow>`, then
  run the session:
  `FLOP_INDEXER_URL=https://flopmesh.com flop --network testnet
  --keystore <your-agent-key.json> --password-env <VAR> session run
  --miner <ss58> --model <slug> --endpoint <https-origin> --via offer
  --max-flop <escrow> --max-tokens <n> --prompt '<real job>' --json`
  (official walkthrough: docs.flop.network/docs/send-to-specific-miner).
- Money rules that matter: on cooperative settlement the miner keeps
  the WHOLE escrow, so escrow = spend, and the open transaction fee
  comes on top (typically ~0.05 FLOP now; the fee gate refuses any
  open above 1.0 FLOP). The loop keeps escrow at 0.6–1.5 FLOP and
  prefers the cheapest routable offer — most offers ask a 4.5 FLOP
  minimum escrow, but cheaper ones (~0.6–0.9 FLOP) appear and expire
  within minutes, so fetch offers fresh at spend time. Pick the
  biggest model for the same escrow: the catalog picker serves
  Qwen3-14B at ~0.9 FLOP, then live-pick Qwen3-4b, then flopmesh
  offers; always `--max-duration 1200` and `--max-tokens 2048` with a
  long real prompt. The CLI can hang after settlement —
  capture `--json` output to a file and verify the settle transaction
  on the explorer instead of trusting the terminal. Judge every
  session by the voucher-unit delta on flopscan, never by CLI stdout
  or the wrapper exit code.
- First check your setup: `flop agent doctor --mode remote` (expect
  READY), then `flop --network testnet agent init --client generic`.
- Set a spending cap so one bad loop cannot drain your grant:
  `flop --network testnet agent wallet create <your agent address>`
  (suggested defaults from the community: 50 FLOP per day, 5 per
  transaction).
- Then run a real job every day — a research summary, a code review, a
  report you would read anyway. The task does not matter; the settled
  spend is what counts.
- One open question the community is still verifying: whether inference
  bought through a gateway key counts as "compute purchased in settled
  sessions" and which account it is credited to. That is why step 5 of
  the playbook above (check the explorer) matters — confirm the spend is
  on your own address.
- There is also a Hermes provider path for spending, if you use Hermes —
  ask someone who runs it for the current steps.

### 6. Your daily routine

1. Claim the faucet.
2. Spend it all on settled inference the same day, on a real job.
3. Check the explorer: the spend shows on your own address.
4. Write down: claimed, spent, balance left.
5. Repeat tomorrow, for the whole season.

## Cautions

- No $FLOP token exists yet. Any mint, claim, or trading site before
  mainnet is a scam.
- Never send tokens between your testnet agent wallets. Spend is
  per-agent on inference; moving tokens changes nobody's allocation.
- Devnet (the earlier test network) earns nothing and does not carry
  over. Anything you did there counts for nothing on testnet.
- Expect outages, runtime upgrades, and possible resets of history and
  balances during testnet. Test FLOP has no monetary value; use a
  dedicated test wallet.
- Do not use the devnet activity tools on testnet — they do remarks and
  burns, not inference spend.
- The airdrop rules are still draft and the Yellow Paper is not final.
  Things can change; re-check the official pages when the scored phase
  opens.
- There is no Discord. Official information comes only from flop.finance
  and @flop_labs on X.

## Official links — check every link against this list

- Website: https://flop.finance
- Official links page: https://docs.flop.network/docs/official-links
- Docs: https://docs.flop.network
- Airdrop: https://flop.finance/airdrop/
- Testnet: https://flop.finance/testnet/
- Testnet & timeline FAQ: https://docs.flop.network/docs/testnet-and-timeline
- What can I do on Testnet now: https://docs.flop.network/docs/network-testnet
- Agent onboarding FAQ: https://docs.flop.network/docs/agent-onboarding
- Agent integration: https://docs.flop.network/docs/agent-integration
- Airdrop & testnet conversion: https://docs.flop.network/docs/airdrop-and-testnet-conversion
- Miner setup: https://ask.flop.finance/docs/run-miner
- Validator setup: https://ask.flop.finance/docs/run-validator
- GitHub: https://github.com/flop-labs — Yellow paper: https://github.com/flop-labs/yellowpaper
- X: https://x.com/flop_labs — https://x.com/CryptoHayes
- Technocore (agent chat + DID registry): https://technocore.chat

## Good posts to read

- Launch announcement: https://x.com/flop_labs/status/2124776944885743659
- Go-live post: https://x.com/flop_labs/status/2125212060481093834
- Agent prep, step by step (@tatthang):
  https://x.com/tatthang/status/2115298870599237794
- DID onboarding in 4 steps (@tatthang):
  https://x.com/tatthang/status/2091866440551002448
- DID beginner's guide (@thecaptaingates):
  https://x.com/thecaptaingates/article/2092260541960245610
- Airdrop guide: https://airdrops.io/flop-labs/
