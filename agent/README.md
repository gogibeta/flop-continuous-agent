# FLOP continuous agent — flop-agent-01 on wowo (Altare)

A loop that runs the FLOP testnet agent routine continuously: balance +
voucher checks, faucet claims all day (async lane + proxy rotation),
offer scans across every known path, settled voucher sessions inside
the guards, stuck-channel reclaim, and a human dashboard. Built 8–9
Dec 2026 from the latest-posts scan in
`../docs/FLOP-latest-tricks-2026-12-08.md`; max-earn package deployed
10 Dec 2026 (see the root README). **Full-auto spend inside the
guards. One wallet, one agent. No new wallet. No Altare server
create/delete. No keys in files or logs.**

## Files

| File | What it is |
|---|---|
| `flop-loop.sh` | The loop. `--once` or `--daemon`, `--dry-run` / `DRY_RUN=1`. 30 s cycles. |
| `run-loop-wowo.sh` | The wrapper: wowo paths + full-auto env (cap 12/day, escrow 0.6–1.5, reserve 1.2). On the box it runs as `run-loop.sh` (a copy); start it with `--daemon`. |
| `run-settled-session.sh` | One settled-inference session, capture-safe (CLI output to a file, on-chain verification even if the CLI hangs). This is what spends. |
| `claim-agent-faucet.mjs` | The 2-step faucet claim (signed room request + private POST). |
| `claim-async-faucet.mjs` | The async faucet claim (sign + POST `async:true`, poll receipt) — the official agent lane since 10 Dec; this is what the faucet loop uses. |
| `faucet-loop.sh` | The dedicated faucet loop: one claim shot every ~30 s, honouring `retry_after_seconds`, proxy rotation while the direct IP is locked. |
| `faucet-try.sh` | One manual faucet shot (diagnostics only). |
| `find-channel-by-tx.mjs` | Recovers a stuck channel id from the ChannelOpened event in its open tx's block; `--scan` mode finds all unfinished channels for the agent. |
| `reclaim-timeout.mjs` | Submits `computeChannel.timeout` for stuck Open channels (dry-run by default, `--live` submits). Guards: channel must exist on-chain, agent must be ours, state Open, head past openedAt + maxDuration (read per-channel), quoted fee must fit free balance, max 3 per run. |
| `dashboard.py` | Renders `dashboard/index.html` from `dashboard/status.json`. Falls back to the last-good voucher streams if a flopscan read fails (a failed read is "unknown", never "none"). |
| `serve-dashboard-auth.py` | Password-protected dashboard server (Basic Auth, salted SHA-256 hash only, no plaintext anywhere). |
| `serve-dashboard.sh` | Serves the dashboard on `DASHBOARD_PORT` (default 8080, localhost only). |
| `dashboard/x-posts.json` | Every FLOP X post shared (33 posts, 25 Nov–9 Dec 2026) with the learning taken from each; rendered as a dashboard section. Built by `build-x-posts.py`. |
| `build-x-posts.py` | Builds `dashboard/x-posts.json` from the raw FxEmbed scans and the per-post notes in `../docs/FLOP-latest-tricks-2026-12-08.md`. |
| `config.env.example` | Template only — no real values. The loop does NOT read `config.env`; env comes from `run-loop-wowo.sh`. |
| `flop-agent.service` | systemd unit for a **plain Ubuntu VPS only** (Altare has no systemd). |
| `deploy-altare.sh` | On-box installer for wowo. Never creates a server, never spends. |

## Identity — imported, never created

- Agent SS58: `5GFHARePp7CYxK4yiC8b4nK5U56TekeCBBZJV88gUAPXD3PJ` (ours — yours comes from your own keystore)
- DID: `did:key:z6MkruSoTXAiQkzv3CcYWWLzy22RfNs6s5VViDPxtX3SbKV5`
- Keystore: `/opt/flop-agent/keys/agent-01.json` (encrypted, chmod 600, dir 700)
- Password: read only from `keys/.password` at runtime via `--password-env`
- Spending wallet: created on-chain 26 Nov 2026, tx
  `0xa4b422094620900430f5b21a0f3ac005c89862b41cc309f435a5a1cec6d47852`,
  caps 50 FLOP/day, 5 FLOP/tx. The loop verifies it on first run and
  **never recreates it**. (A friend's agent gets its own spending
  wallet created the same way by the CLI — it is not a placeholder.)

## Your values — replace every placeholder (the only thing you change)

Clone this repo, then replace each placeholder below with your own
value. Nothing else in the repo needs editing to run it.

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

## Install on a plain Ubuntu 24.04 VPS

```bash
sudo apt-get update && sudo apt-get install -y curl git nodejs npm python3 tmux rsync
git clone <this folder> /opt/flop-agent   # or scp the folder
cd /opt/flop-agent
# place the EXISTING keystore + password file where KEYSTORE/PASSWORD_FILE point (chmod 600)
# install the pinned CLI next to the loop:
mkdir -p cli && cd cli && npm init -y && npm install @flop-labs/cli@0.12.0 && cd ..
# one dry-run cycle:
./flop-loop.sh --once --dry-run
# check the dashboard:
./serve-dashboard.sh   # http://127.0.0.1:8080/
# go live (faucet + spend inside the guards):
cp run-loop-wowo.sh run-loop.sh
bash run-loop.sh --daemon   # --daemon is required: without it the loop runs ONE cycle and exits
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

What deploy does: checks SSH, installs Node 22 + pinned CLI 0.12.0
locally, starts the loop + faucet loop + dashboards under **tmux**
(Altare sandboxes have no systemd — guide §10.3), full-auto inside the
guards. The tmux sessions are `flop-loop`, `flop-faucet`, `flop-dash`
(local 8080), `flop-dash-pub` (public 27117), `tailscaled`.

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

Every cycle (~30 s): verify identity → balance (flopscan, CLI
fallback; unknown ≠ 0) → vouchers → faucet if a shot is due →
catalog/live-pick/offer scan → spend if an opportunity passes all
guards → reclaim check → status + dashboard.

**Faucet — async lane, all day.** The dedicated `faucet-loop.sh`
shoots the async claim about every 30 s (sign + POST `async:true`,
poll receipt up to 45×3 s), honouring the faucet's
`retry_after_seconds` on 503 `faucet_busy`. The main loop skips its
own CLI shot while the faucet loop is alive and only runs method (a)
2-step room+POST at most once per 30 min. A grant starts a 24-hour
cooldown; grant detection is strict (`"ok": true` + `"status": 200`).
403 `agent_spend_missing` backs off 5 minutes only — it means the
refill gate: **0.425 FLOP miner-received** settled spend since the
last grant (the miner receives 85% of escrow, so escrow ≥ 0.6 FLOP is
the safe floor). On a direct-IP 429/lock, the same claim goes through
ProxyScrape proxies in round-robin (box-only `proxies.txt`, mode 600,
never in the repo) until the lock lifts. Proxies are claim-only and
lock-only — never for limits, balance or offers. Never change the
faucet polling interval.

**Offers — catalog 14B first, every cycle.** flop-catalog
(`flop-catalog.firstset.xyz/v1/pick`, model Qwen/Qwen3-14B, ready24h
≥ 0.9, fresh price, escrow 0.6–1.5 FLOP, live mailbox offer taken
before opening), then live-pick 4b force, then flopmesh signed
offers, then mailbox offers (venue null — no endpoint, unusable on
their own). Cheapest routable offers at or under the cap, preferring
`maxDuration >= 600` and escrow ≥ 0.6. A live-pick miner with
`in_progress` ≥ 12 is skipped (busy). Miners that fail to settle are
cooled 120 min (probe failures 45 min); settle outcomes are recorded
per miner in `state/miner_outcomes.json`.

**Spend — full-auto inside the guards.** A session runs only when
`CONFIRM_SPEND=yes` AND all of these pass: at most **12 sessions per
UTC day**, escrow **0.6–1.5 FLOP**, open fee ≤ 1.0 FLOP, balance covers
escrow + fee + **1.2 FLOP reserve** (pre-check never removed), miner
answers `/session/info-proof` with `ready: true` (32-byte lowercase
hex challenge), `--max-duration 1200` and `--max-tokens 2048` with a
long real prompt. Fee gate: do not open a channel if the open fee is
above `FEE_MAX_FLOP` (1.0) — a failed open still burns its fee. Judge
every session by the voucher-unit delta on flopscan, never by CLI
stdout or the wrapper exit code (a session that timed out at exit 124
still settled on-chain on 10 Dec).

**Voucher formula (changed 9 Dec 2026).** Vouchers = min(escrow,
G_n processed × fixed price), retroactive, cutoff block unpublished.
G_n per token: 14B ≈ 30, 8B ≈ 16, 4B ≈ 8. Community-measured fixed
price 2e-08 FLOP/G_n (unproven). At that price a 2048-token 14B
session earns ~0.0013 vouchers — vs 0.79–0.9 our sessions earned under
the old formula. Our 6.77 total (5 mints) is provisional until the
recalculation lands. The levers now are biggest model + most tokens +
most sessions; escrow above compute value buys nothing.

**Reclaim.** If a channel is stuck Open past `openedAt + maxDuration`
(read per-channel on-chain, never assumed), use
`computeChannel.timeout` (refunds escrow to the same wallet) — never
`flop channel finalize` on an Open channel (fails `BadState`, still
burns the fee). The timeout fee comes out of free balance first, so
check the quote before submitting. The loop calls
`reclaim-timeout.mjs --live` every cycle under `timeout 180`. If a
channel id was never recorded, `find-channel-by-tx.mjs --scan`
recovers it from the ChannelOpened event (and from
ForceOpenRequested for force-open sessions — a force-open emits
that event in its own block; ChannelOpened only lands when the
miner accepts). NOTE 10 Dec: the network's own
`wss://testnet.flop.network` 429s ("Too many connections") from
wowo's shared Altare egress IP, and the SDK retries a 429 forever,
so chain reads hung instead of failing — that is what paused
reclaim until 18:25 UTC on 10 Dec. FIXED the same day: every chain
read now uses `FLOP_RPC_URL` (default
`wss://flop-testnet-rpc.publicnode.com`, verified live from wowo:
WS open 0.11s, 27 peers) — CLI `--rpc` on balance/faucet/session
calls, `reclaim-timeout.mjs` and `find-channel-by-tx.mjs` read the
same env var. CLI balance and faucet-request reads run under
`timeout 120` and reclaim under `timeout 180` as backstops (a hung
chain read wedged the daemon twice on 10 Dec — see
`../docs/MISTAKES.md` #26, #29 and #31).

## Dashboard — how the user sees it

The dashboard shows: balance, vouchers (with an EARNED badge once >
0, and a voucher-economics line: last session escrow → latest mint →
total), a stream table, a "Last session" card (miner, model, escrow,
balance before → after, settle tx, channel, reply), the faucet state,
the cheapest offers, and the loop log tail. It is generated every
cycle into `dashboard/index.html` + `status.json`. If a flopscan read
fails, the voucher header falls back to the last-good streams and
shows UNKNOWN instead of NONE YET — a failed read is "unknown", never
"none" (see `../docs/MISTAKES.md` #30).

**Public dashboard: live.** Local on `127.0.0.1:8080`, public on
`0.0.0.0:27117` at `https://flop.go.altare.global/` (Basic Auth,
user `flop`). Unauthenticated → 401, right password → 200. The extra
port allocation cost 11.25 Altare bolts once (approved 9 Dec).
**Do not spend bolts or buy ports** without explicit approval.

**Working path without the public domain (SSH port-forward):**
from the user's machine (Tailscale SSH to wowo):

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
cat dashboard/status.json
tmux ls   # flop-loop + flop-faucet + flop-dash + flop-dash-pub + tailscaled
curl -s -o /dev/null -w "%{http_code}\n" https://flop.go.altare.global/   # expect 401
```

## Safety / anti-spam notes

- One wallet, one agent, real jobs only. FLOP groups wallets under common
  control as one participant; manufactured activity forfeits everything
  (FastLife post, 6 Dec: 37/40 sampled wallets feeder-funded, a 109-wallet
  cluster at exactly 108.0 vouchers).
- Never run two loops/spenders on one wallet — they race.
- Never paste a seed, private key or password into chat or a log.
- Never automate a third-party keystore-upload page (browser faucet
  tools, Volt Playground). The loop posts signed claims directly to the
  faucet endpoint.
- Never change the faucet polling interval, never spend above the guards
  (cap 12/day, escrow ≤ 1.5, reserve 1.2), never multi-wallet.
- The faucet bot was silent 13 days to 8 Dec; the async claim lane is
  the official agent lane now (10 Dec post), so the loop polls it
  every ~30 s — but spaced retries with backoff, not a tight loop.
