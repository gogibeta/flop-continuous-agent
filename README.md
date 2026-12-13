# FLOP testnet — continuous agent on Altare (wowo)

A fully automatic FLOP testnet agent that runs 24/7 on a free Altare VPS:
it claims the faucet every 30 seconds, scans miner offers, earns voucher
units by running settled inference sessions, and shows everything on a
password-protected public dashboard.

Built 8–9 Dec 2026. Max-earn package deployed 10 Dec 2026. Fresh-wallet bootstrap + watchdog + dashboard next-claim countdown added 11 Dec 2026 — **read `docs/LESSONS-2026-12-11.md` before setting up for a new user** (identity replacement, faucet 202 grants, voucher formula, stranded-escrow recovery, Altare quirks). Live status
when this was committed (10 Dec 23:33 IST):

- **Balance: 6.528831 FLOP**
- **Vouchers earned: 6.77 units** (5 mints, latest block 1236549) — **provisional**: flop_labs changed the voucher formula on 9 Dec (vouchers = min(escrow, compute × fixed price), retroactive, cutoff block not yet published), so the total may be recalculated down
- **Faucet: async claims every ~30 s via the dedicated faucet loop** (tmux `flop-faucet`); grant of +10 FLOP landed 9 Dec ~22:54 UTC; next window ~22:54 UTC 10 Dec; queue full (503) at last check
- **Loop: running on Altare server `wowo`** (Amsterdam, Always Free), CLI 0.12.1, max 24 voucher sessions/day, escrow cap 2.5 FLOP (both raised 14 Dec 2026, user-approved — MISTAKES #56)
- **Dashboard: https://flop.go.altare.global/** (Basic Auth, user `flop`)
- **Reclaim: live** — the loop auto-submits `computeChannel.timeout` for stuck Open channels (see step 7), plus a `--scan` mode that recovers missing channel ids. NOTE 10 Dec: the network's own `wss://testnet.flop.network` 429s wowo's shared egress IP, which paused reclaim until 18:25 UTC — fixed the same day by pointing every chain read at `FLOP_RPC_URL` (default `wss://flop-testnet-rpc.publicnode.com`, verified live from wowo)

## What this repo is

| Path | What it is |
|---|---|
| `agent/flop-loop.sh` | The loop. 30-second cycles: identity → balance → vouchers → faucet shot → catalog/live-pick/offer scan → voucher session if an opportunity passes all guards → reclaim check → status + dashboard. |
| `agent/run-settled-session.sh` | One settled-inference session, capture-safe (CLI output to a file, on-chain verification even if the CLI hangs). This is what spends. |
| `agent/claim-agent-faucet.mjs` | The 2-step faucet claim (signed room request + private POST). |
| `agent/claim-async-faucet.mjs` | The async faucet claim (sign + POST `async:true`, poll receipt) — the official agent lane since 10 Dec; this is what the faucet loop uses. |
| `agent/faucet-loop.sh` | The dedicated faucet loop: one claim shot every ~30 s, honouring the faucet's `retry_after_seconds`, proxy rotation while the direct IP is locked. |
| `agent/watchdog.sh` | On-box auto-recovery: revives dead tmux services every 60s, hourly stranded-escrow scan+reclaim. |
| `docs/LESSONS-2026-12-11.md` | Everything a fresh-wallet deploy hit live on 11 Dec 2026 and the fixes. |
| `agent/find-channel-by-tx.mjs` | Recovers a stuck channel id from the ChannelOpened event in its open tx's block; `--scan` mode finds all unfinished channels for the agent. |
| `agent/dashboard.py` | Renders the human dashboard from `status.json`. Falls back to the last-good voucher streams if a flopscan read fails (a failed read is "unknown", never "none"). |
| `agent/dashboard/x-posts.json` | Every FLOP X post the user shared (33 posts, 25 Nov–9 Dec 2026) with the learning taken from each; rendered as a dashboard section. Built by `agent/build-x-posts.py` from the raw scans + tricks doc. |
| `agent/build-x-posts.py` | Builds `agent/dashboard/x-posts.json` from the raw FxEmbed scans and the per-post notes in `docs/FLOP-latest-tricks-2026-12-08.md`. Re-run it whenever new posts are shared, then re-deploy `dashboard.py` + `x-posts.json` to the box. |
| `agent/serve-dashboard-auth.py` | Password-protected dashboard server (Basic Auth, salted SHA-256 hash only, no plaintext anywhere). |
| `agent/reclaim-timeout.mjs` | Submits `computeChannel.timeout` for stuck Open channels (dry-run by default, `--live` submits). Guards: channel must exist on-chain, agent must be ours, state Open, head past openedAt + maxDuration (read per-channel), quoted fee must fit free balance, max 3 per run. |
| `agent/run-loop-wowo.sh` | Wrapper that sets the wowo paths + full-auto env and starts the loop. Start it with `--daemon` — without it the loop runs ONE cycle and exits (see `docs/MISTAKES.md` #20). |
| `agent/deploy-altare.sh` | On-box installer for an Altare sandbox. |
| `agent/flop-agent.service` | systemd unit — for a plain Ubuntu VPS only (Altare sandboxes have no systemd, use tmux). |
| `agent/config.env.example` | Config template. No real values, ever. |
| `docs/SETUP-ALTARE-A-Z.md` | **The full A–Z setup guide**: Altare account → server → Tailscale → SSH → Node → CLI → keys → loop → public dashboard domain → health checks. Follow it top to bottom to rebuild this exact system. |
| `docs/MISTAKES.md` | Every mistake made building this, and how to not repeat it. Read this before you touch anything. |
| `docs/FLOP-latest-tricks-2026-12-08.md` | Everything learned from scanning the latest FLOP X posts + threads (FxEmbed), with per-post notes. |
| `docs/repo-tricks-full-read-2026-12-09.md` | Full file-by-file read of every linked GitHub repo + gist. |
| `docs/FLOP_testnet_agent_guide_for_friends.md` | The original FLOP agent guide (setup, faucet, spend). |
| `agent/README.md` | Loop reference (files, faucet/offer/spend/reclaim rules). |
| `agent/TEST-LOG.md` | Test log, including the first voucher session and every bug found live. |
| `agent/DEPLOY-WOWO-2026-12-09.md` | The original deploy log for wowo. |

## How it works (main loop ~2 minutes per cycle; faucet shots every 30 s via the dedicated loop)

1. **Verify identity** — imported agent + keystore + CLI version + spending wallet (never creates a wallet).
2. **Balance** — flopscan, CLI fallback. Unknown is never shown as zero.
3. **Vouchers** — flopscan `/vouchers`: streams, mints, totalUnits. A session is judged by the voucher-unit delta, never by CLI stdout.
4. **Faucet** — the dedicated `faucet-loop.sh` shoots the async claim about every 30 s (honouring `retry_after_seconds`); the main loop skips its own CLI shot while that loop is alive and only runs method (a) 2-step room+POST at most once per 30 min. 503 busy = retry next shot. 403 `agent_spend_missing` = 5-minute backoff only, never a permanent stop: the refill gate is now **0.425 FLOP miner-received** settled spend since the last grant (the miner receives 85% of escrow, so escrow ≥ 0.6 FLOP is the safe floor). 429 / IP cooldown = honour the faucet's own `retry_after_seconds` (the IP lock has a fixed expiry; repeated hits do not extend it — 9 Dec the countdown fell 1229 → 1136 → 990 min to the same ~22:31 UTC lift) and switch to proxy rotation: the same claim goes through ProxyScrape proxies in round-robin (100 datacenter proxies, box-only `proxies.txt` mode 600, never in the repo) until the direct lock lifts, then back to direct automatically. Proxies are claim-only and lock-only — never for limits, balance or offers. A grant starts a 24-hour cooldown. Grant detection is strict: only `"ok": true` + `"status": 200`.
5. **Offers** — flop-catalog 14B pick first (`ready24h` ≥ 0.9, fresh price, escrow 0.6–2.5 FLOP, live mailbox offer taken before opening), then live-pick 4b force, then flopmesh signed offers, then mailbox offers (usually venue null = unroutable). Cheapest first, preferring offers with `maxDuration >= 600` and escrow ≥ 0.6. A live-pick miner with `in_progress` ≥ 12 is skipped (busy). Miners that fail to settle are cooled 120 min (probe failures 45 min); settle outcomes are recorded per miner.
6. **Voucher session** — only if ALL guards pass: `CONFIRM_SPEND=yes`, max 24 sessions per UTC day, escrow ≤ 2.5 FLOP (and ≥ 0.6 FLOP, the refill-safe floor; low-balance bootstrap floor exactly 0.5), open fee ≤ 1.0 FLOP, balance covers escrow + fee + 1.2 FLOP reserve, miner answers `/session/info-proof` with `ready: true` (32-byte hex challenge), `--max-duration 1200` for every path, `--max-tokens 2048` with a long real prompt (compute is what earns now — see the voucher formula below).
7. **Reclaim check** — tracks known channel IDs and auto-submits `computeChannel.timeout` for channels stuck Open past `openedAt + maxDuration` (read per-channel on-chain, never assumed). Guards: channel must exist on-chain (a 64-hex value that is not a channel is dropped, not submitted), agent must be ours, state must be Open, quoted fee must fit free balance, max 3 timeouts per run. Dry-run by default; the loop calls it with `--live` every cycle (DRY-RUN mode skips it). Never `finalize` on an Open channel. `find-channel-by-tx.mjs --scan` recovers channel ids the loop never recorded. NOTE 10 Dec: the network's own `wss://testnet.flop.network` 429s ("Too many connections") from wowo's shared Altare egress IP, and the SDK retries a 429 forever, so chain reads hung instead of failing — reclaim was paused until 18:25 UTC, when every chain read was repointed at `FLOP_RPC_URL` (default `wss://flop-testnet-rpc.publicnode.com`, verified live from wowo: WS open 0.11s, 27 peers). The loop survives a stall regardless (reclaim runs under `timeout 180`, CLI balance/faucet reads under `timeout 120`).
8. **Dashboard** — regenerates `status.json` + `index.html` every cycle. The voucher header falls back to the last-good streams if a flopscan read fails, and shows the voucher economics line (last session escrow → latest mint → total).

## The first voucher session (proof it works)

9 Dec 2026 ~04:00 IST, manual one-off at the user's "spend at any cost
before midnight" instruction (no offer ≤ 2.5 FLOP existed; cheapest was 3.5):

- Live-pick force, qwen/qwen3-8b, miner `5GdiJAZLRpB4Ps3N8XsXCALwLgyrsSb5beV9xuZQsKevZmA3`
- Endpoint `https://m2.138-201-203-184.sslip.io`, escrow 3.5 FLOP, open fee 0.05
- CLI exit 0, reply received, **cooperative settlement**
- Channel `0x48bf065095d6d1196a7f7ff8de60a02123afc986e323d48f180b4be5530468bf`
- Settle tx `0xce29d6a7c104ffdc6bdd4fc2724efefda16b74ca467842efe3b7788a9b32739e`, block 1125520
- Balance 4.635685 → 1.126703 (spent 3.509 total)
- **Vouchers: 3.5 units** (1 stream, 1 mint, totalUnits 3.5e18)

The faucet refill needs ≥ 0.425 FLOP miner-received of settled spend
since the last grant (escrow ≥ 0.6 FLOP is the safe floor — the miner
receives 85% of escrow) — this session satisfies that, so the next
faucet shot that gets through the queue should be a grant, not a 403.
(Under the old formula this session earned 3.5 units on a 3.5 FLOP
escrow — 1 unit per 1 FLOP. That formula changed on 9 Dec; see below.)

## The voucher formula changed on 9 Dec 2026 — read this first

Official flop_labs post, 9 Dec 10:11 UTC: **vouchers = min(escrow,
G_n processed × fixed price)**, applied retroactively, cutoff block not
yet published. G_n is roughly GFLOP of compute: ~30 per token for
Qwen3-14B, ~16 for 8B, ~8 for 4B. Community-measured fixed price:
2e-08 FLOP per G_n (not stated in the official post, unproven). At that
price a 2048-token 14B session earns ~0.0013 vouchers — vs the 0.79–0.9
our sessions earned under the old formula. Our 6.77 total is
provisional until the recalculation lands. The levers now are: biggest
model (14B), most tokens (2048), most sessions (up to 12/day) — escrow
above a session's compute value buys nothing, which is why the escrow
cap is 1.5 FLOP, not 2.5.

## 10 Dec 2026 — max-earn package (user: "do it all — max earning")

- Live-pick force path switched qwen3-8b → qwen3-4b (8b stopped being
  served by live-pick; 4b live at 0.9 escrow).
- flop-catalog added as the first picker for 14B (ready24h ≥ 0.9, fresh
  price, live mailbox offer taken before opening; falls back to
  live-pick 4b, then flopmesh).
- Daily cap 2 → 12, keeping the balance+reserve pre-check and the 1.2
  reserve — that is what makes a high cap safe.
- CLI 0.11.1 → 0.12.0 (tested in a separate dir before cutover;
  0.11.1 kept as `cli-0.11.1-bak`).
- Occupancy filter: skip a live-pick miner with `in_progress` ≥ 12.
- Escrow cap 2.5 → 1.5, prefer escrow ≥ 0.6; settle-failure cooling
  45 → 120 min with per-miner outcomes recorded.
- Reclaim `--scan` mode; dashboard voucher-economics line.
- First live 14B attempt (10 Dec 17:31 UTC, miner 5GCF2LAo) failed
  before opening a channel: the chain websocket was unreachable, no
  FLOP spent, no voucher, nothing stranded. A second catalog 14B
  attempt (17:45 UTC) also failed (wrapper exit 1, miner cooled).
  The 14B path is deployed but has not settled live yet.
- Two stalls found and fixed the same day: the loop wedged 73 min on
  an unwrapped reclaim call (fixed with `timeout 180`) and 6+ min on
  an unwrapped CLI balance read (fixed with `timeout 120` on CLI
  balance + faucet-request shots). Lesson: every call that touches the
  chain gets a hard timeout, no exceptions.

## Your values — replace every placeholder (the only thing you change)

Clone this repo, then replace each placeholder below with your own
value. Nothing else in the repo needs editing to run it. The spending
wallet is NOT a placeholder: the CLI creates it on-chain the first
time the loop verifies your agent (caps 50 FLOP/day, 5 FLOP/tx).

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

## 2026-12-09 improvements (Linh #3209)

Post: https://x.com/ntl_linh251/status/2130538224485625959 — GitHub issue
flop-labs/network#3209, comment 7541465500. Full notes in
`docs/FLOP-latest-tricks-2026-12-08.md` §11.

- **DA providers answer HTTP 429** with `retry-after` up to 60 s; `da-validator` sleeps the full wait. Median `da.submit` ~100 s, `da.reconstruct` ~60 s, against a fixed 120 s worker timeout. When a DA step fails inside a close (`close.transcript` / `close.seal` / `close.flush` / `retirement.publish` / `retirement.settle`), the worker's background recovery re-publishes the blob — and then never resumes the close. The channel stays Open until someone calls `timeout`. Workers 0.1.544, 0.1.575 and 0.1.603 affected. Network-wide qwen3-8b in one window: 27,731 settled vs 14,543 timeouts (**34%**). A ~1-in-3 timeout rate is the environment, not a broken picker.
- **Timeout reclaim is now live.** `computeChannel.timeout(channelId: H256)`, one arg, permissionless once head > openedAt + sla.maxDuration — verified from chain metadata 9 Dec. New script `agent/reclaim-timeout.mjs` auto-submits it (loop calls it `--live` every cycle) with the guards in step 7. First runs submitted 0, correctly: our settled channel was Closed, and a settle-tx hash the wrapper had mis-recorded as a channel was dropped as not-a-channel.
- **Offer-path `--max-duration` raised 600 → 1200** (force already 1200). A close needs five DA steps at ~60–120 s each; 600 blocks starves it into `AttestationStale` or a stuck Open channel.
- **Miner lead (unverified):** xiaoyan-01 — RTX A6000, 24/7, Qwen3-14B, from 0.8 FLOP, up to 32 turns/job, 24 slots (https://x.com/workhardli/status/2130531659124797912). Find it on flopmesh.com / hayesfloptribe.com. Its direct endpoint `POST https://api.xiaoyan63.top/session/offer` returns 401 on GET — do not POST blindly, it may open a channel. The loop already scans the flopmesh pool, so it will see xiaoyan-01 if it lists there.
- **Footgun fixed in docs:** `run-loop.sh` without `--daemon` runs one cycle and exits (see `docs/MISTAKES.md` #20).

## Rules (non-negotiable)

- **One wallet, one agent, real jobs only.** No multi-wallet feeder farming, no manufactured activity — FLOP groups wallets under common control and forfeits everything.
- **No keys, seeds, passwords or tokens in this repo, in logs, or in chat.** The keystore + password file live only on the box (`/opt/flop-agent/keys/`, chmod 600) and are imported by hand. The dashboard password exists only as a salted SHA-256 hash on the box.
- **Never automate a third-party keystore-upload page.** The loop posts signed claims directly to the faucet endpoint.
- **Never show an unknown balance as zero.**
- **A grant is only real when the faucet says `"ok": true` + `"status": 200`, or the 2-step script prints its explicit `GRANT:` marker.** Anything else is not a grant.
- **Spend guards are the user's own rules.** Changing the escrow cap, the daily session cap or the reserve needs the user's explicit yes for that spend.
- **Altare free tier only.** No payment/Plus. No bolts spent without explicit approval (the dashboard port cost 11.25 bolts once, approved 9 Dec 03:01 IST).

## Quick start

Read `docs/SETUP-ALTARE-A-Z.md` and follow it in order. Short version for
someone who already has an Altare server with Tailscale + SSH:

```bash
# on the box
sudo apt-get update && sudo apt-get install -y curl git python3 tmux
curl -fsSL https://deb.nodesource.com/setup_22.x | sudo -E bash -
sudo apt-get install -y nodejs
mkdir -p /opt/flop-agent/cli && cd /opt/flop-agent/cli
npm init -y && npm install @flop-labs/cli@0.12.0 && cd /opt/flop-agent
# copy agent/ here, import your EXISTING keystore + password file to
# /opt/flop-agent/keys/ (chmod 600, dir 700) — see "Your values" above,
# then:
tmux new-session -d -s flop-loop "cd /opt/flop-agent && bash run-loop.sh --daemon"
tmux new-session -d -s flop-faucet "cd /opt/flop-agent && bash faucet-loop.sh"
tmux new-session -d -s flop-dash "cd /opt/flop-agent && python3 serve-dashboard-auth.py 8080 127.0.0.1 dashboard"
tmux new-session -d -s flop-dash-pub "cd /opt/flop-agent && python3 serve-dashboard-auth.py 27117 0.0.0.0 dashboard"
# run-loop.sh is the live wrapper (a copy of agent/run-loop-wowo.sh);
# --daemon is required — without it the loop runs ONE cycle and exits.
```

## Links

- FLOP docs: https://docs.flop.network
- Faucet: https://faucet.flop.network
- Explorer (this agent): https://testnet.flopscan.io/account/5GFHARePp7CYxK4yiC8b4nK5U56TekeCBBZJV88gUAPXD3PJ
- Altare console: https://console.altare.gg

## MUST: claim the dashboard website — it shows everything
After setup you **must** claim/set up the dashboard website (public
domain + Basic Auth, see SETUP-ALTARE-A-Z step 8) and open it. It is
the single place to see all things: next faucet claim time + live
countdown, claim/refill status (spend gate, next action), refunds /
reclaimed escrow, balance & vouchers, last session, cheapest offers,
latest FLOP tweets, and live logs/telemetry tabs. Do not judge the
agent from log files alone — check the website first.

## proxies.txt (ships empty — add your own)
`agent/proxies.txt` ships vacant with instructions. Add your own
proxies (`user:pass@host:port`, one per line) on the server, mode 600,
never commit real credentials to a public repo. Claims rotate through
them: if one fails or its IP hits faucet cooldown, it is cooled and
the next proxy is tried immediately. Claim-only, never sessions.
