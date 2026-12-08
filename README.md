# FLOP testnet — continuous agent on Altare (wowo)

A fully automatic FLOP testnet agent that runs 24/7 on a free Altare VPS:
it claims the faucet every 30 seconds, scans miner offers, earns voucher
units by running settled inference sessions, and shows everything on a
password-protected public dashboard.

Built 8–9 Dec 2026. Live status when this was committed (9 Dec 04:18 IST):

- **Balance: 1.126703 FLOP** (was 4.635685 before the first voucher session)
- **Vouchers earned: 3.5 units** — first ever on this agent, block 1125520
- **Faucet: polling every 30 s**, queue full (503) at last check, no grant yet
- **Loop: running on Altare server `wowo`** (Amsterdam, Always Free)
- **Dashboard: https://flop.go.altare.global/** (Basic Auth, user `flop`)

## What this repo is

| Path | What it is |
|---|---|
| `agent/flop-loop.sh` | The loop. 30-second cycles: identity → balance → vouchers → faucet shot → offer scan → voucher session if an opportunity passes all guards → reclaim check → status + dashboard. |
| `agent/run-settled-session.sh` | One settled-inference session, capture-safe (CLI output to a file, on-chain verification even if the CLI hangs). This is what spends. |
| `agent/claim-agent-faucet.mjs` | The 2-step faucet claim (signed room request + private POST). |
| `agent/dashboard.py` | Renders the human dashboard from `status.json`. |
| `agent/serve-dashboard-auth.py` | Password-protected dashboard server (Basic Auth, salted SHA-256 hash only, no plaintext anywhere). |
| `agent/run-loop-wowo.sh` | Wrapper that sets the wowo paths + full-auto env and starts the loop. |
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

## How it works (30 seconds)

1. **Verify identity** — imported agent + keystore + CLI version + spending wallet (never creates a wallet).
2. **Balance** — flopscan, CLI fallback. Unknown is never shown as zero.
3. **Vouchers** — flopscan `/vouchers`: streams, mints, totalUnits. A session is judged by the voucher-unit delta, never by CLI stdout.
4. **Faucet** — one CLI shot per cycle (method (a) 2-step room+POST at most once per 30 min). 503 busy = retry next cycle. 403 `agent_spend_missing` = 5-minute backoff only, never a permanent stop. 429 / IP cooldown = 30-minute backoff, honour `retry_after_seconds`. A grant starts a 24-hour cooldown. Grant detection is strict: only `"ok": true` + `"status": 200`.
5. **Offers** — flopmesh signed offers, live-pick, mailbox offers (usually venue null = unroutable). Cheapest first, preferring offers with `maxDuration >= 600`.
6. **Voucher session** — only if ALL guards pass: `CONFIRM_SPEND=yes`, max 2 sessions per UTC day, escrow ≤ 2.5 FLOP, open fee ≤ 1.0 FLOP, balance covers escrow + fee + 1.2 FLOP reserve, miner answers `/session/info-proof` with `ready: true` (32-byte hex challenge), `--max-duration 600` (offer) / `1200` (force).
7. **Reclaim check** — tracks known channel IDs; logs the correct timeout action (`computeChannel.timeout`, never `finalize` on an Open channel). Does not auto-submit a timeout tx.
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
- Explorer (this agent): https://testnet.flopscan.io/accounts/5GFHARePp7CYxK4yiC8b4nK5U56TekeCBBZJV88gUAPXD3PJ
- Altare console: https://console.altare.gg
