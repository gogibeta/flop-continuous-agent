# Setup A–Z — rebuild this exact system on Altare

This guide rebuilds the FLOP continuous agent exactly as it runs on the
Altare server `wowo` (9 Dec 2026). Follow it top to bottom. Every command
was run for real; nothing here is guessed from docs alone.

**What you end up with:** a free Altare VPS running the loop 24/7
(faucet claim every 30 s, offer scans, voucher sessions inside the guards),
a password-protected public dashboard at `https://<label>.go.altare.global/`,
and a 2-hour health check that fixes the loop and redeploys it.

**What you need before you start:**
- An Altare account (free tier only — no payment/Plus anywhere in this guide).
- A FLOP testnet agent you already created (keystore + password). This
  guide **imports** an existing wallet; it never creates one.
- A machine you control to run commands from (the "admin machine" below).
  The original build used a Linux VM; any Linux/macOS terminal works.
- About 1–2 hours the first time, most of it waiting on the faucet and the
  dashboard port to apply.

---

## 0. The pieces (so the steps make sense)

| Piece | What it is | Where it lives |
|---|---|---|
| Altare server `wowo` | Ubuntu 24.04 sandbox, 1.25 vCPU / 4.4 GiB / 15 GiB, Always Free, node `nl-ams03` Amsterdam | Altare console |
| Tailscale | Private network between your admin machine and the server; SSH goes over it | `100.124.32.17` (`muse-wowo`) |
| `flop-loop.sh` | The loop (30 s cycles) | `/opt/flop-agent/flop-loop.sh` |
| `run-settled-session.sh` | One settled session (the only thing that spends) | `/opt/flop-agent/run-settled-session.sh` |
| `claim-agent-faucet.mjs` | 2-step faucet claim | `/opt/flop-agent/claim-agent-faucet.mjs` |
| `dashboard.py` + `serve-dashboard-auth.py` | Human dashboard + password server | `/opt/flop-agent/` |
| Altare API token | `servers:view`, `servers:power`, `servers:console` — no `servers:network` | Altare console → API tokens |
| Public dashboard | Extra port allocation + `go.altare.global` domain, Basic Auth | `https://flop.go.altare.global/`, port 27117 |

The loop never calls Altare. Altare is only the computer it runs on.

---

## 1. Altare account and server

1. Sign up at https://console.altare.gg (free tier). Note the account name
   and team — ours is account `Sagar`, team `Default`, plan **Always Free**.
2. Create a server: **Sandbox, Ubuntu 24.04**. Ours is named `wowo`,
   id `c0bf1385-8adf-4e8c-ae83-41648beae922`, shortId `3442e13a`,
   node `nl-ams03` (Amsterdam). Any node works; pick one close to you.
   Spec at creation: 1.25 vCPU / 4.4 GiB / 15 GiB.
3. Wait for it to show Running, then open its page. Note three things:
   - the **SSH allocation** (ours: `nl-ams03.altare.global:25339`)
   - the **SSH domain** (ours: `wowo.go.tryaltare.ai`)
   - the **server page URL** (`https://console.altare.gg/server/<id>`)
4. Add your SSH public key in the console (Settings / SSH keys) so you can
   SSH in. Ours is an Ed25519 key, fingerprint
   `SHA256:U1MYVwOCWT3TZ9XvVEYMaGYATzisThqc4EK/fUs6MWs`.
5. **Do not create or delete servers casually.** The two servers before
   `wowo` (`muse-vps` in Brisbane, then a `muse` server in Singapore)
   disappeared from the panel on 7–8 Dec with no notice. If a server is
   gone, check the Altare status page first — absence with all components
   Operational means it is really gone, not hidden by an outage — then
   decide, don't assume.

## 2. Altare API token (for power + list, not for domains)

1. Console → API tokens → create a token. Name it something obvious
   (ours: `dfdfg`). Scopes: `servers:view`, `servers:power`,
   `servers:console`. **No expiry** (set that deliberately; a token that
   expires silently kills your power control).
2. Save the token value somewhere safe **outside this repo** (password
   manager). It is shown once.
3. Verify it: `GET https://api.altare.gg/self` and `GET .../servers` must
   return 200 and list your server. (The helper in this project is
   `custom.altare` — not part of this repo; any `curl` with the token
   works.)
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
# approve the device in the Tailscale admin panel (a human clicks the link)
tailscale --socket=/root/tailscale/tailscaled.sock status
tailscale --socket=/root/tailscale/tailscaled.sock set --ssh=true
```

- **Do NOT use `--outbound-proxy`** — that flag does not exist on
  tailscaled 1.106.4 and the daemon exits immediately. (This exact
  mistake cost a revival once.)
- Every `tailscale` command on the box needs
  `--socket=/root/tailscale/tailscaled.sock`.
- **On your admin machine**, install Tailscale the same way and `tailscale
  up`, approve the device, and note the server's tailnet IP (ours:
  `100.124.32.17`, name `muse-wowo`).
- **SSH over Tailscale from the admin machine:**

```bash
ssh root@100.124.32.17 'hostname; whoami'
# must print the server hostname: 3442e13a-99b7-4189-ae91-aa4b33d2f1ac
```

- **If SSH says "host key verification failed" after a restart:** the
  sandbox's host key changed. Verify first — hostname must match,
  `/opt/flop-agent/` must exist, tmux timestamps must be sane — then
  re-accept with `ssh -o StrictHostKeyChecking=accept-new ...`. Never
  accept a changed key blind.

**Revive after every sandbox restart** (files persist, processes don't):
tailscaled (command above) → `tailscale set --ssh=true` → `sshd` if
needed → restart the tmux sessions in step 7.

## 4. On the box: Node, CLI, folders

```bash
# SSH in (Tailscale) as root
ssh root@100.124.32.17

# Node 22 — Ubuntu apt ships Node 18, which is too old for the FLOP CLI
curl -fsSL https://deb.nodesource.com/setup_22.x | bash -
apt-get install -y nodejs curl git python3 tmux
node --version   # must be 22.x (ours: 22.23.5)
npm --version    # 10.9.9

mkdir -p /opt/flop-agent/cli /opt/flop-agent/keys /opt/flop-agent/claim-deps
cd /opt/flop-agent/cli && npm init -y
npm install @flop-labs/cli@0.11.1   # PIN this version; check for a newer
cd /opt/flop-agent                  # release after any chain upgrade
/opt/flop-agent/cli/node_modules/.bin/flop --version
```

## 5. Import your existing FLOP agent (never create a new one)

You need: the encrypted keystore JSON (`agent-01.json`) and its password
file. Both already exist from your original agent setup.

```bash
# copy them to the box (from the admin machine — never paste them in chat)
scp agent-01.json root@100.124.32.17:/opt/flop-agent/keys/
scp .password     root@100.124.32.17:/opt/flop-agent/keys/
# on the box:
chmod 700 /opt/flop-agent/keys
chmod 600 /opt/flop-agent/keys/agent-01.json /opt/flop-agent/keys/.password
# verify the identity matches your agent address:
FLOP_PW=$(cat /opt/flop-agent/keys/.password)
/opt/flop-agent/cli/node_modules/.bin/flop --network testnet \
  --keystore /opt/flop-agent/keys/agent-01.json --password-env FLOP_PW \
  keys inspect
# must print your agent SS58 (ours: 5GFHARePp7CYxK4yiC8b4nK5U56TekeCBBZJV88gUAPXD3PJ)
```

- The spending wallet must already exist on-chain (ours: created 26 Nov
  2026, tx `0xa4b42209...`, caps 50/day, 5/tx). The loop verifies it on
  first run and **never recreates it**.
- Check the balance before you go live:
  `curl https://testnet.flopscan.io/api/accounts/<YOUR_SS58>`

## 6. Copy the code and fix the claim-script paths

```bash
# from the admin machine (rsync may not exist on your admin box — tar works)
tar czf /tmp/flop-agent.tar.gz -C /path/to/this/repo agent
scp /tmp/flop-agent.tar.gz root@100.124.32.17:/opt/
# on the box:
cd /opt/flop-agent && tar xzf /tmp/flop-agent.tar.gz
# the claim script needs its polkadot deps ON THE BOX:
cd /opt/flop-agent/claim-deps && npm init -y
npm install @polkadot/keyring @polkadot/util-crypto
# agent/claim-agent-faucet.mjs in this repo already points at the box paths
# (/opt/flop-agent/claim-deps/node_modules, /opt/flop-agent/keys/...) — it is
# the exact file running on wowo. The builder-machine original is kept as
# agent/claim-agent-faucet.mjs.orig-muse-paths (see MISTAKES.md #8).
```

Then set the wrapper env (this is `agent/run-loop-wowo.sh` — read it, it
is the whole config): `FLOP_DIR`, `KEYSTORE`, `PASSWORD_FILE`, `CLI`,
`CLAIM_SCRIPT`, `SETTLED_WRAPPER`, `LOOP_INTERVAL_SECS=30`,
`CONFIRM_SPEND=yes`, `SPEND_MAX_ESCROW_FLOP=2.5`, `FEE_MAX_FLOP=1.0`,
`MIN_FREE_RESERVE_FLOP=1.2`. The loop does **not** read `config.env` —
env must come from this wrapper.

## 7. Start the loop + dashboard (tmux — no systemd on Altare)

```bash
# on the box, from /opt/flop-agent:
# 1) dry run first — spends nothing, proves identity/balance/offers:
./run-loop-wowo.sh --once --dry-run

# 2) go live in tmux:
tmux new-session -d -s flop-loop "cd /opt/flop-agent && ./run-loop-wowo.sh --daemon"
tmux new-session -d -s flop-dash  "cd /opt/flop-agent && python3 serve-dashboard-auth.py 8080 127.0.0.1 dashboard"
# (the public dashboard on port 27117 comes in step 8; start the local one first)

tmux ls
# flop-loop, flop-dash, tailscaled — all three must be there
tail -5 logs/flop-loop-$(date -u +%Y-%m-%d).jsonl
curl -s http://127.0.0.1:8080/ | head -c 200   # 200 + HTML = dashboard up
```

The loop's first live cycle verifies identity, reads the balance, checks
vouchers, takes a faucet shot, scans offers and writes the dashboard.
Watch one full cycle before you walk away.

## 8. Public dashboard: extra port + domain + password

This is console-only (the API token cannot do it) and it costs bolts.

1. **Check your bolt balance first** (console → Billing/Wallet). Ours was
   61.41 before, 50.16 after — the extra allocation slot costs **11.25
   bolts once**.
2. Console → your server → Network → buy an extra allocation slot. A new
   port is assigned (ours: **27117** on `nl-ams03.altare.global`).
3. Network → add domain → pick the new port → label it (ours: `flop`) →
   `https://flop.go.altare.global/`. Up to 5 domains per app under
   `go.altare.global`, HTTPS.
4. **Restart the server** (API power restart or console) — the new
   allocation only applies after a restart. Expect a 502 until then.
5. Revive after the restart (§3): tailscaled → `set --ssh=true` → sshd →
   restart `flop-loop` and `flop-dash` tmux sessions.
6. Start the **public** dashboard server on the new port (password
   protected — see below) and the local one:
   ```bash
   tmux new-session -d -s flop-dash-pub "cd /opt/flop-agent && python3 serve-dashboard-auth.py 27117 0.0.0.0 dashboard"
   ```
7. Set the dashboard password as a **hash only**:
   ```bash
   python3 - <<'PY'
   import hashlib, secrets
   salt = secrets.token_hex(16)
   pw = input("dashboard password: ")
   print(salt + "$" + hashlib.sha256((salt + pw).encode()).hexdigest())
   PY
   # write that one line to /opt/flop-agent/.dashboard_pw_hash (mode 600)
   # the plaintext password is never stored in any file
   ```
   Username is `flop`.
8. Verify from outside: no credentials → **401**; right user/password →
   **200** and the page title `FLOP agent — flop-agent-01 status`.
   If you get 502, the server restart in step 4 hasn't applied yet — wait
   and re-check, don't rebuild anything.

## 9. What "working" looks like

- `tmux ls` shows `flop-loop`, `flop-dash`, `flop-dash-pub`, `tailscaled`.
- Every ~30 s a new cycle in `logs/flop-loop-<today-UTC>.jsonl`: identity →
  balance → vouchers → faucet shot → offers → spend decision → reclaim →
  status.
- Faucet shots mostly return 503 `faucet_busy` (queue full) — that is
  normal. A 403 `agent_spend_missing` means the ≥ 0.5 FLOP settled-spend
  gate; it only backs off 5 minutes. A grant returns `"ok": true` +
  `"status": 200` and starts a 24-hour cooldown.
- The dashboard shows balance, **vouchers earned in units** (with an
  EARNED badge once > 0), a stream table, a "Last session" card (miner,
  model, escrow, balance before → after, settle tx, channel, reply), the
  faucet state, the cheapest offers, and the loop log tail.
- A voucher session only runs when every guard passes (see README). The
  first one earned 3.5 units on a 3.5 FLOP escrow — 1 unit per 1 FLOP.

## 10. The 2-hour health check

Set up a recurring check (ours is a Muse scheduled job,
`flop-wowo-2h-check`, every 2 hours) that does this and stays silent when
everything is healthy:

1. SSH/Tailscale reachable? `tmux ls` shows all four sessions?
2. Loop log: last cycle within the last few minutes? Any `GRANT LANDED`,
   voucher-unit change, or error?
3. Balance + vouchers from flopscan (never trust the dashboard alone).
4. Public dashboard: unauthenticated → 401, authenticated → 200.
5. If a script bug is found: fix the master copy in this repo,
   syntax-check it (`bash -n`, `python3 -m py_compile`), copy it to
   `/opt/flop-agent`, restart the affected tmux session, verify in the logs.
6. Report only changes, breakage, fixes, grants, voucher earnings, or a
   needed approval. Never spend above the guards, never use multiple
   wallets, never automate a keystore-upload tool, never spend Altare
   bolts without explicit approval.

## 11. Daily Altare reward (separate routine, same account)

The Altare daily bolt reward is a separate scheduled claim (~06:41 IST)
that reports balance/streak. It is not part of this repo's loop. Keep it
running — the streak bonus rebuilds from zero if a day is skipped — and
never extend its scope without an explicit yes.
