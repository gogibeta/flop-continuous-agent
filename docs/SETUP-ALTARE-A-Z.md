# Setup A–Z — rebuild this exact system on Altare

**Reader: an AI agent, not a human.** This guide is written for an agent
that will execute every step itself. Follow it as a program: run each
command, check the stated expected output, and stop at the first step
whose verification fails. Do not guess, do not skip a verification, do not
improvise a different tool. Anything marked **HUMAN** below needs a real
person (an approval only they can give); everything else you do yourself.

**What you end up with:** a free Altare VPS running the loop 24/7
(faucet claim every 30 s, offer scans, voucher sessions inside the
guards, timeout reclaim for stuck channels), a password-protected public
dashboard at `https://<label>.go.altare.global/`, and a 2-hour health
check that fixes the loop and redeploys it.

**Execution rules for the agent:**
1. Run commands from the admin machine unless a step says "on the box".
   The admin machine is any Linux/macOS terminal you control.
2. After every command, compare the output to the **Expected** line. If
   it does not match, stop and diagnose — do not continue to the next step.
3. Never print, paste, or write a secret (keystore password, API token,
   dashboard password) into chat, a log, or this repo. Secrets live only
   in the files named below, chmod 600.
4. Never create a FLOP wallet. This guide **imports** an existing agent.
5. Never spend Altare bolts or FLOP without the HUMAN approval named in
   that step. The only spends in this guide are the 11.25-bolt dashboard
   port (step 8) and the loop's own guarded voucher sessions (step 7).
6. Keep every file in this repo byte-identical to the live box. After any
   fix, sync master → box → GitHub and verify hashes (see step 10).

**You need before you start (HUMAN provides, you verify):**
- An Altare account, free tier only, no payment/Plus anywhere.
- A FLOP testnet agent that already exists: encrypted keystore JSON +
  its password file. You import them; you never create them.
- The dashboard password the HUMAN chose (you store only its hash).
- About 1–2 hours the first time, most of it waiting on the faucet and
  the dashboard port to apply.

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

---


## 0.1 Muse VM access — read first (verified 2026-12-11/12, nl-ams04)
- **Direct SSH to the Altare allocation port is blocked from the Muse
  VM** by its egress proxy (only standard web ports; CONNECT to the
  allocation port is rejected). **Tailscale is required, not optional**,
  when your admin machine is a Muse VM. (Our hfsdfi box was reached by
  direct SSH — that route does not work for every node/VM; if CONNECT
  is rejected, go Tailscale immediately, do not debug SSH.)
- **Always offer the identity explicitly with an absolute path:**
  `ssh -i /home/hatch/.ssh/id_ed25519 -o IdentitiesOnly=yes ...`
  The VM shell may run as root, where `~` is /root and the key at
  /home/hatch/.ssh is never offered → `Permission denied (publickey)`.
- **Altare sandbox Tailscale operator check:** shell is uid 0 but
  processes run as UID 988 (`container`); plain `tailscale up` fails
  `Access denied: checkprefs access denied`. Working path: config-file
  mode — `/root/tailscale/config.json` with `"OperatorUser": "container"`,
  `"Hostname": "YOUR_HOSTNAME"`, Version alpha0 — plus
  userspace-networking, and interactive login via LocalAPI
  (`POST /localapi/v0/login-interactive` on the socket) to get the
  auth URL for the human to approve.
- **Altare sshd port inside the box** is the allocation port (e.g.
  25260), not 22: SSH over Tailscale is `ssh -p YOUR_SSH_PORT
  root@YOUR_TAILNET_IP`. Userspace tailscaled forwards the tailnet IP
  to localhost ports.
- **Host key rotates per connection:** add
  `-o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null`.
- **Web console terminal is flaky** ("Failed to send command" toasts,
  commands never execute). Use it only for one short revive command,
  never long setup.
- **Long setup must run in tmux on the box**, logging to a file you
  poll: a foreground SSH `npm install` dies on disconnect
  (`client_loop: send disconnect: Broken pipe`) leaving a half tree
  and an orphan npm. Before `rm -rf /opt/flop-agent`, kill orphan npm
  by exact process name — `pkill -f npm` matches your own SSH command
  line and kills your shell — wait, then rm.
- **Placeholders are everywhere:** grep `5F`, `did:key`, `YOUR_`
  across `*.sh *.mjs *.py` (not just wallet/DID — server name/id/node
  in flop-loop.sh status writer, dashboard port in watchdog.sh).
  `YOUR_DASHBOARD_PORT` is only known after buying the allocation
  slot: patch it in watchdog + revive script after purchase, before
  the server restart.
- **Bootstrap balance near zero is normal:** faucet 503 faucet_busy
  is the queue, guards correctly refuse spends until a grant lands.

## 0. The pieces

| Piece | What it is | Where it lives |
|---|---|---|
| Altare server `wowo` | Ubuntu 24.04 sandbox, 1.25 vCPU / 4.4 GiB / 15 GiB, Always Free, node `nl-ams03` Amsterdam | Altare console |
| Tailscale | Private network between admin machine and server; SSH goes over it | `YOUR_TAILNET_IP` (`YOUR_HOSTNAME`) |
| `flop-loop.sh` | The loop (30 s cycles) | `/opt/flop-agent/flop-loop.sh` |
| `run-settled-session.sh` | One settled session (the only thing that spends) | `/opt/flop-agent/run-settled-session.sh` |
| `claim-agent-faucet.mjs` | 2-step faucet claim | `/opt/flop-agent/claim-agent-faucet.mjs` |
| `reclaim-timeout.mjs` | Timeout reclaim for stuck Open channels | `/opt/flop-agent/reclaim-timeout.mjs` |
| `dashboard.py` + `serve-dashboard-auth.py` | Human dashboard + password server | `/opt/flop-agent/` |
| Altare API token | `servers:view`, `servers:power`, `servers:console` — no `servers:network` | Altare console → API tokens |
| Public dashboard | Extra port allocation + `go.altare.global` domain, Basic Auth | `https://flop.go.altare.global/`, port 27117 |

The loop never calls Altare. Altare is only the computer it runs on.

---

## 1. Altare account and server

**HUMAN:** creates the account and the server in the console. You verify
what they made.

1. Verify the account: console at https://console.altare.gg shows plan
   **Always Free**. Record the account name and team (ours: account
   `Sagar`, team `Default`).
2. Verify the server: **Sandbox, Ubuntu 24.04**, status Running. Record
   the id, shortId, node, and spec (ours: `wowo`,
   id `c0bf1385-8adf-4e8c-ae83-41648beae922`, shortId `3442e13a`,
   node `nl-ams03` Amsterdam, 1.25 vCPU / 4.4 GiB / 15 GiB). Any node
   works; pick one close to the HUMAN.
3. Record three things from the server page:
   - the **SSH allocation** (ours: `nl-ams03.altare.global:25339`)
   - the **SSH domain** (ours: `wowo.go.tryaltare.ai`)
   - the **server page URL** (`https://console.altare.gg/server/<id>`)
4. **HUMAN** adds your SSH public key in the console (Settings / SSH
   keys). Verify by SSHing in (step 3, public SSH path).
   **Expected:** the SSH login works with that key. Ours is Ed25519,
   fingerprint `SHA256:U1MYVwOCWT3TZ9XvVEYMaGYATzisThqc4EK/fUs6MWs`.
5. **Do not create or delete servers casually.** The two servers before
   `wowo` (`muse-vps` in Brisbane, then a `muse` server in Singapore)
   disappeared from the panel on 7–8 Dec with no notice. If a server is
   gone, check the Altare status page first — absence with all
   components Operational means it is really gone, not hidden by an
   outage — then ask the HUMAN, don't assume.

## 2. Altare API token (for power + list, not for domains)

1. **HUMAN** creates the token in Console → API tokens. Name it
   something obvious (ours: `dfdfg`). Scopes: `servers:view`,
   `servers:power`, `servers:console`. **No expiry** (set that
   deliberately; a token that expires silently kills your power control).
2. The token value is shown once. **HUMAN** saves it in their password
   manager. It never goes in this repo, in chat, or in a file on the box.
3. Verify it from the admin machine:
   ```bash
   curl -s -H "Authorization: Bearer <TOKEN>" https://api.altare.gg/self
   curl -s -H "Authorization: Bearer <TOKEN>" https://api.altare.gg/servers
   ```
   **Expected:** both return HTTP 200; the servers list contains your
   server id from step 1.
4. Know the limits (verified 8 Dec 2026): the token **cannot** create /
   delete / move apps, read single-server detail (`403
   TOKEN_ROUTE_NOT_ALLOWED`), spend bolts, manage members/tokens, set SSH
   keys, or send live console commands. Power start/stop/restart works.
   Domains and extra ports are **console-only** (step 8).

## 3. Tailscale — the private network (do this before anything else)

Altare sandboxes have no systemd, and `sshd`/`tailscaled` do **not**
auto-start after a sandbox restart. Tailscale is how you reach the box
reliably.

**On the server** (via the console terminal the first time, or SSH):

```bash
# install Tailscale (userspace mode — no kernel module on a sandbox)
curl -fsSL https://tailscale.com/install.sh | sh
# start it with saved state (paths matter — use these exactly)
tmux new-session -d -s tailscaled \
  'tailscaled --tun=userspace-networking \
              --state=/root/tailscale/tailscaled.state \
              --socket=/root/tailscale/tailscaled.sock \
              --config=/root/tailscale/tailscaled.conf \
              2>&1 | tee /root/tailscale/tailscaled.log'
tailscale --socket=/root/tailscale/tailscaled.sock up
# HUMAN approves the device in the Tailscale admin panel (clicks the link)
tailscale --socket=/root/tailscale/tailscaled.sock status
tailscale --socket=/root/tailscale/tailscaled.sock set --ssh=true
```

**Expected:** `tailscale status` shows the server with its tailnet IP
(YOUR_TAILNET_IP).

- **Do NOT use `--outbound-proxy`** — that flag does not exist on
  tailscaled 1.106.4 and the daemon exits immediately. (This exact
  mistake cost a revival once.)
- Every `tailscale` command on the box needs
  `--socket=/root/tailscale/tailscaled.sock`.
- **On the admin machine**, install Tailscale the same way, `tailscale
  up`, **HUMAN** approves the device, and record the server's tailnet IP.
- **Verify SSH over Tailscale from the admin machine:**
  ```bash
  ssh -i /home/hatch/.ssh/id_ed25519 -o IdentitiesOnly=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -p YOUR_SSH_PORT root@YOUR_TAILNET_IP 'hostname; whoami'
  ```
  **Expected output:** the server hostname
  (your server hostname) and `root`.
- **If SSH says "host key verification failed" after a restart:** the
  sandbox's host key changed. Verify first — hostname must match,
  `/opt/flop-agent/` must exist, tmux timestamps must be sane — then
  re-accept with `ssh -o StrictHostKeyChecking=accept-new ...`. Never
  accept a changed key blind.

**Revive after every sandbox restart** (files persist, processes don't):
tailscaled (command above) → `tailscale set --ssh=true` → `sshd` if
needed → restart the tmux sessions in step 7.

## 4. On the box: Node, CLI, folders

Run on the box over Tailscale SSH, as root:

```bash
# Node 22 — Ubuntu apt ships Node 18, which is too old for the FLOP CLI
curl -fsSL https://deb.nodesource.com/setup_22.x | bash -
apt-get install -y nodejs curl git python3 tmux
node --version   # Expected: 22.x (ours: 22.23.5)
npm --version    # Expected: 10.x (ours: 10.9.9)

mkdir -p /opt/flop-agent/cli /opt/flop-agent/keys /opt/flop-agent/claim-deps
cd /opt/flop-agent/cli && npm init -y
npm install @flop-labs/cli@0.12.0   # PIN this version; check for a newer
cd /opt/flop-agent                  # release after any chain upgrade
/opt/flop-agent/cli/node_modules/.bin/flop --version
```
**Expected:** the CLI prints `0.12.0`. (Upgraded 0.11.1 → 0.12.0 on
10 Dec 2026: tested first in /opt/flop-agent/cli-0.12.0-test — version,
wrapper DRY_RUN, and the exact session-run arg shape with a wrong
password, which reached keystore unlock with no "unknown option" error
and no channel opened — then cut over. SDK 0.17.0 NOT needed:
claim-deps holds only @polkadot/@polkadot-api, and the faucet claim
path does not use the CLI.)

## 5. Import your existing FLOP agent (never create a new one)

You need: the encrypted keystore JSON (`agent-01.json`) and its password
file. Both already exist from the original agent setup.

```bash
# copy them to the box (from the admin machine — never paste them in chat)
scp -i /home/hatch/.ssh/id_ed25519 -o IdentitiesOnly=yes agent-01.json root@YOUR_TAILNET_IP:/opt/flop-agent/keys/
scp -i /home/hatch/.ssh/id_ed25519 -o IdentitiesOnly=yes .password root@YOUR_TAILNET_IP:/opt/flop-agent/keys/
# on the box:
chmod 700 /opt/flop-agent/keys
chmod 600 /opt/flop-agent/keys/agent-01.json /opt/flop-agent/keys/.password
# verify the identity matches your agent address:
FLOP_PW=$(cat /opt/flop-agent/keys/.password)
/opt/flop-agent/cli/node_modules/.bin/flop --network testnet \
  keys inspect /opt/flop-agent/keys/agent-01.json
```
**Expected:** the output prints YOUR agent SS58 (YOUR_WALLET_ADDRESS). If it prints a
different address, stop — you imported the wrong keystore.

- The spending wallet must already exist on-chain (ours: created 26 Nov
  2026, tx `0xa4b42209...`, caps 50/day, 5/tx). The loop verifies it on
  first run and **never recreates it**.
- Check the balance before you go live:
  ```bash
  curl -s https://testnet.flopscan.io/api/accounts/<YOUR_SS58>
  ```
  **Expected:** a JSON object with a `free`/`balance` field. Record the
  value; "unknown" is a valid state, zero is not assumed.

## 6. Copy the code and install the claim + reclaim deps

```bash
# from the admin machine (rsync may not exist on your admin box — tar works)
tar czf /tmp/flop-agent.tar.gz -C /path/to/this/repo agent
scp /tmp/flop-agent.tar.gz root@YOUR_TAILNET_IP:/opt/
# on the box:
cd /opt/flop-agent && tar xzf /tmp/flop-agent.tar.gz
# the claim + reclaim scripts need their polkadot deps ON THE BOX:
cd /opt/flop-agent/claim-deps && npm init -y
npm install @polkadot/keyring @polkadot/util-crypto @polkadot/api@14
# agent/claim-agent-faucet.mjs in this repo already points at the box paths
# (/opt/flop-agent/claim-deps/node_modules, /opt/flop-agent/keys/...) — it is
# the exact file running on wowo. The builder-machine original is kept as
# agent/claim-agent-faucet.mjs.orig-muse-paths (see MISTAKES.md #8).
# agent/reclaim-timeout.mjs also uses /opt/flop-agent paths and the same
# keystore; it needs @polkadot/api for computeChannel.timeout.
```
**Expected:** `ls /opt/flop-agent/claim-deps/node_modules/@polkadot/api`
exists; `node --check /opt/flop-agent/reclaim-timeout.mjs` prints nothing
(syntax OK); `bash -n /opt/flop-agent/flop-loop.sh` prints nothing.

Then read the wrapper env (this is `agent/run-loop-wowo.sh` — it is the
whole config): `FLOP_DIR`, `KEYSTORE`, `PASSWORD_FILE`, `CLI`,
`CLAIM_SCRIPT`, `SETTLED_WRAPPER`, `LOOP_INTERVAL_SECS=30`,
`CONFIRM_SPEND=yes`, `SPEND_MAX_ESCROW_FLOP=1.5`,
`MAX_SPENDS_PER_DAY=12`, `FEE_MAX_FLOP=1.0`,
`MIN_FREE_RESERVE_FLOP=1.2`. The loop does **not** read `config.env` —
env must come from this wrapper. On the box the wrapper runs as
`run-loop.sh` (a copy of `run-loop-wowo.sh`); start it with
`--daemon` — without it the loop runs ONE cycle and exits.

## 7. Start the loop + dashboard (tmux — no systemd on Altare)

Run on the box, from `/opt/flop-agent`:

```bash
# 1) dry run first — spends nothing, proves identity/balance/offers:
./run-loop-wowo.sh --once --dry-run
```
**Expected:** one cycle completes, logs `cycle done`, no spend, no claim.

```bash
# 2) go live in tmux. THE --daemon FLAG IS REQUIRED. The wrapper runs
# as run-loop.sh on the box (a copy of agent/run-loop-wowo.sh — copy it
# first): `bash run-loop.sh` alone runs ONE cycle (MODE defaults to
# "once") and exits, and the tmux session closes. This exact mistake
# killed the loop on 9 Dec 11:21 IST (see MISTAKES.md #20).
cp run-loop-wowo.sh run-loop.sh
tmux new-session -d -s flop-loop "cd /opt/flop-agent && bash run-loop.sh --daemon >> logs/loop-$(date -u +%F).log 2>&1"
tmux new-session -d -s flop-faucet "cd /opt/flop-agent && ./faucet-loop.sh >> logs/faucet-loop-$(date -u +%F).log 2>&1"
tmux new-session -d -s flop-dash  "cd /opt/flop-agent && python3 serve-dashboard-auth.py 8080 127.0.0.1 dashboard"
tmux new-session -d -s flop-dash-pub "cd /opt/flop-agent && python3 serve-dashboard-auth.py 27117 0.0.0.0 dashboard"
# (the public dashboard on port 27117 needs the step-8 allocation first;
# if it is not bought yet, start the local one and add the pub session later)

tmux ls
# Expected: flop-loop, flop-faucet, flop-dash, flop-dash-pub, tailscaled — all there
sleep 60; grep -c "cycle start" logs/loop-$(date -u +%F).log
# Expected: >= 2 (the daemon loops every ~30 s; one cycle is not proof it loops)
ps aux | grep flop-loop.sh | grep -v grep
# Expected: at least one process. If tmux shows the session but ps shows
# nothing, the loop died after one cycle — you forgot --daemon. Restart it.
curl -s http://127.0.0.1:8080/ | head -c 200   # Expected: 200 + HTML
```

The loop's first live cycle verifies identity, reads the balance, checks
vouchers, takes a faucet shot, scans offers, runs the reclaim check, and
writes the dashboard. Watch two full cycles before you walk away.

**Log files:** the loop writes its stdout to the tmux pane unless you
tee/redirect it (the command above redirects to
`logs/loop-<today-UTC>.log`). If a log file is missing, read the pane:
`tmux capture-pane -t flop-loop -p | tail -20`.

Before step 8, read `docs/LESSONS-2026-12-11.md` — fresh-wallet bootstrap, faucet grant shapes (202), voucher formula, watchdog, and Altare SSH/domain quirks verified 11 Dec 2026. Start `agent/watchdog.sh` in tmux `flop-watchdog` after step 7 so dead services revive within 60s.

## MUST: claim the dashboard website — it shows everything
After setup you **must** claim/set up the dashboard website (public
domain + Basic Auth, see SETUP-ALTARE-A-Z step 8) and open it. It is
the single place to see all things: next faucet claim time + live
countdown, claim/refill status (spend gate, next action), refunds /
reclaimed escrow, balance & vouchers, last session, cheapest offers,
latest FLOP tweets, and live logs/telemetry tabs. Do not judge the
agent from log files alone — check the website first.

## 8. Public dashboard: extra port + domain + password

This is console-only (the API token cannot do it) and it costs bolts.
**HUMAN approval required before step 2** (bolt spend).

1. Check your bolt balance first (console → Billing/Wallet). Ours was
   61.41 before, 50.16 after — the extra allocation slot costs **11.25
   bolts once**.
2. **HUMAN** buys the extra allocation slot in Console → server →
   Network. A new port is assigned (ours: **27117** on
   `nl-ams03.altare.global`).
3. **HUMAN** adds the domain in Network → add domain → pick the new
   port → label it (ours: `flop`) →
   `https://flop.go.altare.global/`. Up to 5 domains per app under
   `go.altare.global`, HTTPS.
4. **Restart the server** (API power restart or console) — the new
   allocation only applies after a restart. Expect a 502 until then.
5. Revive after the restart (§3): tailscaled → `set --ssh=true` → sshd →
   restart `flop-loop`, `flop-faucet`, and `flop-dash` tmux sessions
   (with `--daemon` — step 7).
6. Start the **public** dashboard server on the new port:
   ```bash
   tmux new-session -d -s flop-dash-pub "cd /opt/flop-agent && python3 serve-dashboard-auth.py 27117 0.0.0.0 dashboard"
   ```
7. Set the dashboard password as a **hash only** (**HUMAN** supplies the
   password once, you hash it, the plaintext is never stored):
   ```bash
   python3 - <<'PY'
   import hashlib, secrets
   salt = secrets.token_hex(16)
   pw = input("dashboard password: ")
   print(salt + "$" + hashlib.sha256((salt + pw).encode()).hexdigest())
   PY
   # write that one line to /opt/flop-agent/.dashboard_pw_hash (mode 600)
   ```
   Username is `flop`.
8. Verify from outside: no credentials → **401**; right user/password →
   **200** and the page title `FLOP agent — flop-agent-01 status`.
   If you get 502, the server restart in step 4 hasn't applied yet — wait
   and re-check, don't rebuild anything.

## 9. What "working" looks like

- `tmux ls` shows `flop-loop`, `flop-faucet`, `flop-dash`,
  `flop-dash-pub`, `tailscaled`.
- `ps aux | grep flop-loop.sh` shows a live process, and the loop log
  gains a new `cycle start` every ~30–45 s.
- Every cycle: identity → balance → vouchers → faucet shot → offers →
  spend decision → reclaim → status.
- Faucet shots mostly return 503 `faucet_busy` (queue full) — that is
  normal. A 403 `agent_spend_missing` means the refill gate: **0.425
  FLOP miner-received** settled spend since the last grant (the miner
  receives 85% of escrow, so escrow ≥ 0.6 FLOP is the safe floor); it
  only backs off 5 minutes. A grant returns `"ok": true` +
  `"status": 200` and starts a 24-hour cooldown. Claims use the async
  lane (sign + POST `async:true`, poll receipt); proxy rotation is
  claim-only while the direct IP is locked.
- The dashboard shows balance, **vouchers earned in units** (with an
  EARNED badge once > 0, UNKNOWN if a read fails — a failed read is
  "unknown", never "none"), a stream table, a voucher-economics line
  (last session escrow → latest mint → total), a "Last session" card
  (miner, model, escrow, balance before → after, settle tx, channel,
  reply), the faucet state, the cheapest offers, and the loop log tail.
- A voucher session only runs when every guard passes (see README):
  max 12 sessions/day, escrow 0.6–1.5 FLOP, fee ≤ 1.0, balance covers
  escrow + fee + 1.2 reserve. The first one earned 3.5 units on a 3.5
  FLOP escrow — that was under the OLD formula (1 unit per 1 FLOP).
  **The formula changed 9 Dec 2026:** vouchers = min(escrow, compute
  G_n × fixed price), retroactive, cutoff block unpublished;
  community-measured price 2e-08 FLOP/G_n (unproven). At that price a
  2048-token 14B session earns ~0.0013 vouchers. Our 6.77 total (5
  mints) is provisional until the recalculation lands. The levers now
  are biggest model (14B via the flop-catalog picker) + most tokens
  (2048) + most sessions (12/day); escrow above compute value buys
  nothing.
- **Max-earn (10 Dec 2026):** catalog 14B pick first, then live-pick
  4b force, then flopmesh offers; skip a live-pick miner with
  `in_progress` ≥ 12; settle-failure cooling 120 min (probe failures
  45 min); reclaim `--scan` mode. First live 14B attempt (10 Dec
  17:31 UTC) failed before opening a channel — the chain websocket
  was unreachable, no FLOP spent, nothing stranded. The 14B path is
  deployed but has not settled live yet.
- **Timeouts on every chain call:** CLI balance and faucet-request
  reads run under `timeout 120`, reclaim under `timeout 180` — a hung
  chain read wedged the daemon twice on 10 Dec (MISTAKES.md #26, #29).
  **Chain RPC (fixed 10 Dec 18:25 UTC):** the network's own
  `wss://testnet.flop.network` 429s ("Too many connections") from
  wowo's shared Altare egress IP, and the SDK retries a 429 forever,
  so chain reads hung instead of failing — that paused reclaim and
  failed the 17:31 UTC 14B session ("RPC unreachable"). Every chain
  read now uses `FLOP_RPC_URL` (default
  `wss://flop-testnet-rpc.publicnode.com`, verified live from wowo:
  WS open 0.11s, 27 peers, not syncing): the CLI gets `--rpc` on
  balance/faucet/session calls, `reclaim-timeout.mjs` and
  `find-channel-by-tx.mjs` read the same env var, and
  `run-loop-wowo.sh` exports it. Override it in the environment if
  PublicNode ever 429s too. The 17:49 UTC stranded channel was
  recovered with `--scan` and reclaimed the same evening (+0.886 FLOP
  net of fee).
- **Reclaim:** every cycle the loop runs `reclaim-timeout.mjs --live`.
  It submits `computeChannel.timeout()` only for OUR channels that are
  still Open past `openedAt + sla.maxDuration`, with the quoted fee
  fitting the free balance (max 3 per run). A settled channel is skipped;
  a 64-hex value that is not a channel on-chain is dropped from
  `state/known_channels.json`. Every decision is logged to
  `logs/reclaim-<today-UTC>.log`. If a cycle ever shows
  `timeout-submitted`, verify the tx hash on flopscan and record the
  refunded escrow.
- **Why the reclaim matters (flop-labs/network#3209, 9 Dec 2026):** DA
  providers answer HTTP 429 with retry-after up to 60 s, so miner closes
  fail and channels stay Open; one stuck publication makes a miner
  report `is_ready: false` and vanish from the gateway. `timeout()` is
  the permissionless fix, and it is also how a buyer gets a stuck escrow
  back. Network-wide, 34% of qwen3-8b sessions timed out in one measured
  window — a failed session is usually the DA layer, not your miner pick.

## 10. The 2-hour health check

Set up a recurring check (ours is a scheduled job,
`flop-wowo-2h-check`, every 2 hours) that does this and stays silent when
everything is healthy:

1. SSH/Tailscale reachable? `tmux ls` shows all five sessions?
   `ps aux | grep flop-loop.sh` shows a live process? (A tmux session
   with no process means the loop died after one cycle — see step 7.)
2. Loop log: last `cycle start` within the last few minutes? Any `GRANT
   LANDED`, voucher-unit change, `timeout-submitted`, or error?
3. Balance + vouchers from flopscan (never trust the dashboard alone).
4. Public dashboard: unauthenticated → 401, authenticated → 200.
5. Faucet loop: last shot within the last ~60 s? If the dedicated loop
   is dead, the main loop resumes its own CLI shot automatically — check
   that it did.
6. If a script bug is found: fix the master copy in this repo,
   syntax-check it (`bash -n`, `node --check`, `python3 -m py_compile`),
   copy it to `/opt/flop-agent`, restart the affected tmux session
   (with `--daemon` for the loop), verify in the logs, then sync the repo
   and verify hashes (step 11).
7. Report only changes, breakage, fixes, grants, voucher earnings,
   timeout reclaims, or a needed approval. Never spend above the guards,
   never use multiple wallets, never automate a keystore-upload tool,
   never spend Altare bolts without explicit approval.

## 11. Keeping the repo exactly the same as the box

After any fix, in this order:
1. Edit the master copy in this repo.
2. Syntax-check it.
3. Copy it to `/opt/flop-agent` (scp; rsync may not exist on the admin
   machine — tar works).
4. Restart the affected tmux session and verify the fix in the logs.
5. Copy the same file into this repo's `agent/` staging copy.
6. Commit + push to the private repo.
7. Verify: `sha256sum` of the live file on the box equals the staging
   file, and the git blob SHA on GitHub matches. If any hash differs,
   the repo is not exact — fix it before doing anything else.
8. Never commit keystores, password files, the dashboard hash, tokens,
   `proxies.txt`, `state/`, `logs/`, `sessions/`, generated dashboard
   output, `cli/` / `claim-deps/` / `node_modules/`, or a real
   `config.env`. Run a secrets scan before every push (see step 11 of
   the root README's rules and `.gitignore`).

## 12. Daily Altare reward (separate routine, same account)

The Altare daily bolt reward is a separate scheduled claim (~06:41 IST)
that reports balance/streak. It is not part of this repo's loop. Keep it
running — the streak bonus rebuilds from zero if a day is skipped — and
never extend its scope without an explicit yes.
