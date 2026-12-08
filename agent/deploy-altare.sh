#!/usr/bin/env bash
# deploy-altare.sh — install the FLOP continuous agent ON the Altare box.
#
# RUN THIS ON WOWO ITSELF (after copying this folder to the box), or run
# it from the Muse VM with WOWO_TAILSCALE_IP set and it will scp+ssh.
# It assumes wowo is ALREADY RUNNING (user started it 8 Dec 23:59 IST via
# the Altare API power start, 200 ok:true). It does NOT start wowo, does
# NOT create/delete any server, makes NO Altare API calls, touches NO SSH
# config on the Muse VM, spends NO bolts, buys NO ports, and starts NO
# spend. Default mode is DRY-RUN (loop in plan-only mode).
#
# What it does on the box:
#   1. Verifies the box is up (SSH reachable; if not, prints the revive
#      commands from the Altare guide §10.3 and stops).
#   2. Installs Node.js 22 (if missing), installs the pinned CLI
#      @flop-labs/cli@0.11.1 locally (no global install needed).
#   3. Copies this folder to /opt/flop-agent, EXCLUDING any keystore/
#      password (those must already exist on the box — the deploy NEVER
#      copies keys; the user copies keys/agent-01.json + keys/.password
#      themselves, chmod 600, or points KEYSTORE at an existing path).
#   4. Altare has NO systemd, so the loop runs under tmux (session
#      name flop-loop), not as a systemd service. The .service file in
#      this folder is for a plain Ubuntu VPS only.
#   5. Starts the loop in DRY-RUN mode and the dashboard server, then
#      prints how to reach the dashboard (SSH port-forward; see README).
#
# Usage on the box:
#   bash deploy-altare.sh [--live]     # --live still never spends; it only
#                                      # allows real faucet attempts (spend
#                                      # still needs CONFIRM_SPEND=yes)
# Usage from the Muse VM (needs wowo Tailscale IP + Tailscale SSH):
#   WOWO_TAILSCALE_IP=<ip> bash deploy-altare.sh
set -u
SRC_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DEST="${DEST:-/opt/flop-agent}"
WOWO="${WOWO_TAILSCALE_IP:-}"
LIVE=0
[ "${1:-}" = "--live" ] && LIVE=1

fail() { echo "ERROR: $*" >&2; exit 1; }

if [ -n "$WOWO" ]; then
  echo "== Deploying to wowo via Tailscale SSH ($WOWO) =="
  echo "NOTE: this copies the folder only. Keys are NEVER copied by this script."
  ssh "root@$WOWO" "mkdir -p /opt" || fail "cannot SSH to wowo ($WOWO) — is it running? Check the console; if the sandbox restarted, revive Tailscale/sshd per Altare guide §10.3 (tmux tailscaled + set --ssh=true) and retry. Do NOT create a new server."
  # Exclude any key material, logs and state from the copy.
  rsync -av --exclude='keys' --exclude='logs' --exclude='state' --exclude='dashboard' \
    "$SRC_DIR/" "root@$WOWO:$DEST/" || fail "rsync to wowo failed"
  ssh "root@$WOWO" "cd $DEST && bash deploy-altare.sh $([ "$LIVE" = 1 ] && echo --live)"
  echo "== Deployed. Dashboard: ssh -L 8080:127.0.0.1:8080 root@$WOWO, then http://127.0.0.1:8080/ =="
  exit 0
fi

# --- running ON the box from here ---
echo "== On-box install (wowo) =="
hostname; whoami; uname -a
command -v node >/dev/null 2>&1 || {
  echo "Installing Node.js 22..."
  curl -fsSL https://deb.nodesource.com/setup_22.x | bash - || fail "nodesetup failed"
  apt-get install -y nodejs || fail "nodejs install failed"
}
node --version; npm --version
mkdir -p "$DEST"
# If this script was copied with the folder, files are already here; if run
# standalone, copy from the source dir (same dir as this script).
cp -r "$SRC_DIR"/* "$DEST"/ 2>/dev/null || true
chmod +x "$DEST/flop-loop.sh" "$DEST/serve-dashboard.sh" "$DEST/deploy-altare.sh" 2>/dev/null || true
# Pinned CLI, local install next to the loop (mirrors ~/workspace/flop-testnet/cli).
if [ ! -x "$DEST/cli/node_modules/.bin/flop" ]; then
  echo "Installing pinned CLI @flop-labs/cli@0.11.1 (local, runtime 1014049)..."
  mkdir -p "$DEST/cli" && cd "$DEST/cli" && npm init -y >/dev/null 2>&1
  npm install --no-audit --no-fund @flop-labs/cli@0.11.1 || fail "CLI install failed"
fi
"$DEST/cli/node_modules/.bin/flop" --version
# Keys must already be on the box, placed by the user — never by this script.
if [ -f "$HOME/workspace/flop-testnet/keys/agent-01.json" ]; then
  echo "Keystore found at default path."
elif [ -f "/root/flop-keys/agent-01.json" ]; then
  echo "Keystore found at /root/flop-keys/agent-01.json — set KEYSTORE/PASSWORD_FILE accordingly."
else
  echo "WARN: no keystore found on this box. Copy keys/agent-01.json + keys/.password yourself (chmod 600), then set KEYSTORE and PASSWORD_FILE in config.env. The loop will run read-only checks until then."
fi
# Altare has no systemd: tmux session for the loop.
if command -v tmux >/dev/null 2>&1; then
  tmux kill-session -t flop-loop 2>/dev/null || true
  if [ "$LIVE" = "1" ]; then
    tmux new-session -d -s flop-loop "cd $DEST && ./flop-loop.sh --daemon"
    echo "Loop started in tmux (LIVE faucet windows; spend still plan-only unless CONFIRM_SPEND=yes)."
  else
    tmux new-session -d -s flop-loop "cd $DEST && DRY_RUN=1 ./flop-loop.sh --daemon"
    echo "Loop started in tmux (DRY-RUN)."
  fi
  tmux new-session -d -s flop-dash "cd $DEST && DASHBOARD_PORT=8080 ./serve-dashboard.sh" 2>/dev/null || true
else
  echo "WARN: tmux not found — install it (apt-get install -y tmux) and start the loop manually:"
  echo "  cd $DEST && DRY_RUN=1 nohup ./flop-loop.sh --daemon > logs/loop.out 2>&1 &"
fi
echo "== Done. Verify: tmux ls; tail logs; curl http://127.0.0.1:8080/ =="
echo "Dashboard from your machine: ssh -L 8080:127.0.0.1:8080 root@<wowo-tailnet-ip>, then http://127.0.0.1:8080/"
