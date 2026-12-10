# FLOP testnet — continuous agent on Altare (wowo)

A fully automatic FLOP testnet agent that runs 24/7 on a free Altare VPS:
it claims the faucet every 30 seconds, scans miner offers, earns voucher
units by running settled inference sessions, and shows everything on a
password-protected public dashboard.

Built 8–9 Dec 2026. Live status when this was committed (9 Dec 11:24 IST):

- **Balance: 1.126703 FLOP** (was 4.635685 before the first voucher session)
- **Vouchers earned: 3.5 units** — first ever on this agent, block 1125520
- **Faucet: polling every 30 s via the dedicated faucet loop** (tmux `flop-faucet`), queue full (503) at last check, no grant yet
- **Loop: running on Altare server `wowo`** (Amsterdam, Always Free)
- **Dashboard: https://flop.go.altare.global/** (Basic Auth, user `flop`)
- **Reclaim: live** — the loop now auto-submits `computeChannel.timeout` for stuck Open channels (see step 7)

## What this repo is

| Path | What it is |
|---|---|
| `agent/flop-loop.sh` | The loop. 30-second cycles: identity → balance → vouchers → faucet shot → offer scan → voucher session if an opportunity passes all guards → reclaim check → status + dashboard. |
| `agent/run-settled-session.sh` | One settled-inference session, capture-safe (CLI output to a file, on-chain verification even if the CLI hangs). This is what spends. |
| `agent/claim-agent-faucet.mjs` | The 2-step faucet claim (signed room request + private POST). |
| `agent/dashboard.py` | Renders the human dashboard from `status.json`. |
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
4. **Faucet** — the dedicated `faucet-loop.sh` shoots the CLI faucet request about every 30 s (honouring `retry_after_seconds`); the main loop skips its own CLI shot while that loop is alive and only runs method (a) 2-step room+POST at most once per 30 min. 503 busy = retry next shot. 403 `agent_spend_missing` = 5-minute backoff only, never a permanent stop. 429 / IP cooldown = honour the faucet's own `retry_after_seconds` (the IP lock has a fixed expiry; repeated hits do not extend it — 9 Dec the countdown fell 1229 → 1136 → 990 min to the same ~22:31 UTC lift) and switch to proxy rotation: the same claim goes through ProxyScrape proxies in round-robin (100 datacenter proxies, box-only `proxies.txt` mode 600, never in the repo) until the direct lock lifts, then back to direct automatically. Proxies are claim-only and lock-only — never for limits, balance or offers. A grant starts a 24-hour cooldown. Grant detection is strict: only `"ok": true` + `"status": 200`.
5. **Offers** — flopmesh signed offers, live-pick, mailbox offers (usually venue null = unroutable). Cheapest first, preferring offers with `maxDuration >= 600`.
6. **Voucher session** — only if ALL guards pass: `CONFIRM_SPEND=yes`, max 2 sessions per UTC day, escrow ≤ 2.5 FLOP, open fee ≤ 1.0 FLOP, balance covers escrow + fee + 1.2 FLOP reserve, miner answers `/session/info-proof` with `ready: true` (32-byte hex challenge), `--max-duration 1200` for BOTH offer and force paths (raised from 600 on the offer path 9 Dec — DA close steps take ~60–120 s each and a 600-block window starves the close).
7. **Reclaim check** — tracks known channel IDs and auto-submits `computeChannel.timeout` for channels stuck Open past `openedAt + maxDuration` (read per-channel on-chain, never assumed). Guards: channel must exist on-chain (a 64-hex value that is not a channel is dropped, not submitted), agent must be ours, state must be Open, quoted fee must fit free balance, max 3 timeouts per run. Dry-run by default; the loop calls it with `--live` every cycle (DRY-RUN mode skips it). Never `finalize` on an Open channel.
8. **Dashboard** — regenerates `status.json` + `index.html` every cycle.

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

The faucet refill needs ≥ 0.5 FLOP of settled spend since the last grant —
this session satisfies that, so the next faucet shot that gets through the
queue should be a grant, not a 403.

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
npm init -y && npm install @flop-labs/cli@0.11.1 && cd /opt/flop-agent
# copy agent/ here, import your EXISTING keystore + password file to
# /opt/flop-agent/keys/ (chmod 600, dir 700), then:
tmux new-session -d -s flop-loop "cd /opt/flop-agent && ./run-loop-wowo.sh --daemon"
tmux new-session -d -s flop-dash "cd /opt/flop-agent && python3 serve-dashboard-auth.py 8080 127.0.0.1 dashboard"
```

## Links

- FLOP docs: https://docs.flop.network
- Faucet: https://faucet.flop.network
- Explorer (this agent): https://testnet.flopscan.io/account/5GFHARePp7CYxK4yiC8b4nK5U56TekeCBBZJV88gUAPXD3PJ
- Altare console: https://console.altare.gg

## Quick Setup & Update on Altare (for You or Your Muse Agent)

All runtime scripts (`flop-loop.sh`, `faucet-loop.sh`, `claim-async-faucet.mjs`, `run-settled-session.sh`, `reclaim-timeout.mjs`) auto-detect your wallet SS58 address from `keys/agent-01.json` (no hardcoded personal address edits required).

1. **First-time setup** on an Altare container:
   - Place your encrypted keystore at `/opt/flop-agent/keys/agent-01.json` and password at `/opt/flop-agent/keys/.password` (`chmod 600`).
   - *(Optional)* Add HTTP proxies (`user:pass@ip:port`, one per line) at `/opt/flop-agent/proxies.txt` (`chmod 600`) for direct-IP `429` rotation.
2. **Install or update** (preserves `keys/`, `state/`, `logs/`, `proxies.txt`, and `.dashboard_pw_hash`):
   ```bash
   git clone https://github.com/gogibeta/flop-continuous-agent.git /tmp/flop-repo
   cd /tmp/flop-repo/agent && bash deploy-altare.sh --live
   ```
   To update an existing installation later, `git -C /tmp/flop-repo pull && cd /tmp/flop-repo/agent && bash deploy-altare.sh --live`.
