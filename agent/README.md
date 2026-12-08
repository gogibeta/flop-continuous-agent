# FLOP continuous agent — flop-agent-01 on wowo (Altare)

A loop that runs the FLOP testnet agent routine continuously: balance +
voucher checks, faucet attempts through the day (all legitimate methods),
offer scans across every known path, spend *planning* (spend itself needs
an explicit yes + cap), stuck-channel reclaim planning, and a human
dashboard. Built 8–9 Dec 2026 from the latest-posts scan in
`../FLOP-latest-tricks-2026-12-08.md`. **No auto-spend. No new wallet.
No Altare server create/delete. No keys in files or logs.**

## Files

| File | What it is |
|---|---|
| `flop-loop.sh` | The loop. `--once` or `--daemon`, `--dry-run` / `DRY_RUN=1`. |
| `dashboard.py` | Renders `dashboard/index.html` from `dashboard/status.json`. |
| `serve-dashboard.sh` | Serves the dashboard on `DASHBOARD_PORT` (default 8080, localhost only). |
| `config.env.example` | Template only — no real values. Copy to `config.env`. |
| `flop-agent.service` | systemd unit for a **plain Ubuntu VPS only** (Altare has no systemd). |
| `deploy-altare.sh` | On-box installer for wowo. Never creates a server, never spends. |
| `state/` | Loop state (last faucet window/grant, balance, cheapest offers). |
| `logs/` | JSONL loop log + raw faucet output, one file per day. |
| `dashboard/` | Generated `status.json` + `index.html` (regenerated each cycle). |

## Identity — imported, never created

- Agent SS58: `5GFHARePp7CYxK4yiC8b4nK5U56TekeCBBZJV88gUAPXD3PJ`
- DID: `did:key:z6MkruSoTXAiQkzv3CcYWWLzy22RfNs6s5VViDPxtX3SbKV5`
- Keystore: `~/workspace/flop-testnet/keys/agent-01.json` (encrypted, chmod 600)
- Password: read only from `keys/.password` at runtime via `--password-env`
- Spending wallet: already created on-chain 26 Nov 2026, tx
  `0xa4b422094620900430f5b21a0f3ac005c89862b41cc309f435a5a1cec6d47852`,
  caps 50 FLOP/day, 5 FLOP/tx. The loop verifies it on first run and
  **never recreates it**.

## Install on a plain Ubuntu 24.04 VPS

```bash
sudo apt-get update && sudo apt-get install -y curl git nodejs npm python3 tmux rsync
git clone <this folder> /opt/flop-agent   # or scp the folder
cd /opt/flop-agent
cp config.env.example config.env   # edit: timing, caps; leave CONFIRM_SPEND=no
# place the EXISTING keystore + password file where KEYSTORE/PASSWORD_FILE point (chmod 600)
# install the pinned CLI next to the loop:
mkdir -p cli && cd cli && npm init -y && npm install @flop-labs/cli@0.11.1 && cd ..
# one dry-run cycle:
./flop-loop.sh --once --dry-run
# check the dashboard:
./serve-dashboard.sh   # http://127.0.0.1:8080/
# go live (faucet windows on, spend still plan-only):
sudo cp flop-agent.service /etc/systemd/system/
sudo systemctl daemon-reload && sudo systemctl enable --now flop-agent
```

## Install on wowo (Altare)

Wowo is the **only** server on the account (id
`c0bf1385-8adf-4e8c-ae83-41648beae922`, shortId `3442e13a`, 4516 MiB /
15360 MiB / 125% CPU, node nl-ams03). The user started it 8 Dec 23:59 IST
via the Altare API power start (200 `{"ok": true}`,
lastActivity `server:power` 2026-12-08T18:30:01Z) and confirmed it running
9 Dec 00:00 IST. **Do not power it again, do not create a new server.**

```bash
# from the Muse VM (needs wowo's Tailscale IP):
WOWO_TAILSCALE_IP=<ip> bash deploy-altare.sh
# or on the box itself after copying the folder there:
bash deploy-altare.sh
```

What deploy does: checks SSH, installs Node 22 + pinned CLI 0.11.1
locally, starts the loop + dashboard under **tmux** (Altare sandboxes
have no systemd — guide §10.3), in DRY-RUN mode by default.
`--live` allows real faucet windows; spend still needs `CONFIRM_SPEND=yes`.

**Verify wowo is actually running** — the Altare API `list` has no live
running/stopped field, and a power-start 200 only proves the request was
accepted. Verify via SSH/Tailscale (`hostname; whoami`) or the console.
If the sandbox restarted, revive Tailscale/sshd per the Altare guide
§10.3 before deploying:

```bash
tmux new-session -d -s tailscaled \
  'tailscaled --tun=userspace-networking \
              --state=/root/tailscale/tailscaled.state \
              --socket=/root/tailscale/tailscaled.sock \
              --config=/root/tailscale/tailscaled.conf \
              2>&1 | tee /root/tailscale/tailscaled.log'
tailscale --socket=/root/tailscale/tailscaled.sock status
tailscale --socket=/root/tailscale/tailscaled.sock set --ssh=true
```

## How the loop works

Every cycle (default 30 min): verify identities → balance (flopscan,
CLI fallback; unknown ≠ 0) → vouchers → faucet if a window is due →
offer scan → spend plan → reclaim check (read-only) → status + dashboard.

**Faucet — try often, all day (user instruction).** A window opens every
`FAUCET_WINDOW_MINUTES` (default 30, faucet retries every 30 min; grant cooldown 24h). In a window the loop
tries, in order: (a) the existing 2-step room+POST flow
(`claim-agent-faucet.mjs`, once); (b) the CLI `faucet request` retry
burst (up to 20 tries, ≥60s + jitter apart, honouring
`retry_after_seconds`; stops on 429/`ip_cooldown`, on 403
`agent_spend_missing` — that one needs ≥0.5 FLOP settled spend first and
no claim loop fixes it — or on a grant). (c) The browser-console polling
tool (8–14s polling from your own IP, vibeman post) is **manual only**:
it needs a human browser + keystore upload, so the loop logs it as a
fallback and never automates it. A grant still pays once per 24h rolling
cap; after a grant, windows pause until the cooldown passes. Every
attempt is logged raw in `logs/faucet-raw-<date>.log`.

**Offers — all paths, every cycle.** flopmesh signed offers (with
endpoints), the community live-pick endpoint
(`live.138-201-203-184.sslip.io/pick`, returns a ready miner + endpoint +
open-fee), the official mailbox offers (venue null — no endpoint, so
unusable for a session on their own), and the three AirdropKor miners
(pikachumania / legendbtc / miner2.legendbtc.trade, min deposits
0.8 / 0.5 / ~0 FLOP). Cheapest routable offers at or under the cap are
listed on the dashboard.

**Spend — plan-only by default.** A session runs only when
`CONFIRM_SPEND=yes` AND `SPEND_MAX_ESCROW_FLOP` is set AND a routable
offer's escrow is ≤ that cap AND the balance covers escrow + fee
estimate. Otherwise the loop logs `spend refused (...)` and plans only.
Two methods are planned: `offer` (flopmesh signed offer, `--via offer`,
executed by `../run-settled-session.sh`) and `force` (live-pick ready
miner, `--via force`, 1 FLOP escrow sessions as in the mattdreams post —
needs the same confirmation; see the doc for the exact recipe and the
127.0.0.1:8645 loopback trap it avoids). Fee gate: do not open a channel
if the open fee is above `FEE_MAX_FLOP` (default 1.0) — fees spiked to
8–22 FLOP on 4–7 Dec and are capped/normal again since runtime 1014049
(8 Dec), but check every time; a failed open still burns its fee.

**Reclaim.** If a channel is stuck Open past 1200 blocks (~20 min), use
`computeChannel.timeout` (refunds escrow to the same wallet) — never
`flop channel finalize` on an Open channel (fails `BadState`, still burns
the fee). The timeout fee comes out of free balance first, so check the
quote before submitting. The loop only checks and logs; a reclaim tx
needs the same explicit confirmation as a spend.

## Dashboard — how the user sees it

The dashboard shows: balance, vouchers, last faucet attempt + result,
next faucet window, cheapest ≤cap offers, last settled spend + explorer
link, spending-wallet state, Altare server status, loop health/log tail.
It is generated every cycle into `dashboard/index.html` + `status.json`.

**Public Altare domain: NOT possible with the current token/box setup,
so no public URL is promised.** Verified against the Altare docs
(`docs.altare.gg/altare-api/domains`, checked 9 Dec 2026): every domain
points at one of an app's ports; domains and ports both need the
`servers:network` scope; our token has only `servers:view`, `servers:power`,
`servers:console`. Up to 5 domains per app under `go.altare.global`,
HTTPS; buying more port slots costs bolts and is console-only. **Do not
spend bolts or buy ports, do not request a new token scope** — those are
user decisions. If the user later adds a domain in the console (Network
tab → add domain → pick the dashboard port → `https://<label>.go.altare.global`),
point it at the dashboard port and it will just work.

**Working path today (no public domain needed): SSH port-forward.**
From the user's machine (Tailscale SSH to wowo):

```bash
ssh -L 8080:127.0.0.1:8080 root@<wowo-tailnet-ip>
# then open http://127.0.0.1:8080/ in a browser
```

Or on the box itself: `curl http://127.0.0.1:8080/`.

## 100mseek — not used

Checked `https://100milionseek.top/docs` (8 Dec): 100mseek is a free
OpenAI-compatible LLM API proxy for one model (`deepseek-v4.1-flash-free`,
100M tokens/day free with an email-signup key). It has nothing to do with
Altare deployment and nothing to do with FLOP (no faucet, no miners, no
vouchers, no chain). It is **not** wired into this system. See the doc
for the full paragraph.

## Status checks

```bash
tail -f logs/flop-loop-$(date -u +%Y-%m-%d).jsonl
cat logs/status-$(date -u +%Y-%m-%d).md
cat dashboard/status.json
tmux ls   # on Altare: flop-loop + flop-dash sessions
```

## Safety / anti-spam notes

- One wallet, one agent, real jobs only. FLOP groups wallets under common
  control as one participant; manufactured activity forfeits everything
  (FastLife post, 6 Dec: 37/40 sampled wallets feeder-funded, a 109-wallet
  cluster at exactly 108.0 vouchers).
- Never run two loops/spenders on one wallet — they race.
- Never paste a seed, private key or password into chat or a log.
- The faucet bot was silent 13 days to 8 Dec; the loop retries on a
  schedule because the faucet itself says "please keep trying" (official
  8 Dec post), but spaced retries with backoff — not a tight loop.
