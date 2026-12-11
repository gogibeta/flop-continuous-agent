#!/usr/bin/env bash
# deploy-altare.sh — idempotent install & update for FLOP continuous agent on Altare.
# Safe for both initial setup (by a user or Muse agent) and live updates:
# NEVER overwrites keys/, state/, logs/, proxies.txt, or .dashboard_pw_hash.
#
# Usage on the Altare box:
#   bash deploy-altare.sh --live    # deploy/update & start all 3 tmux sessions
#   bash deploy-altare.sh           # deploy/update in DRY_RUN=1 mode
set -u
SRC_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DEST="${DEST:-/opt/flop-agent}"
LIVE=0
[ "${1:-}" = "--live" ] && LIVE=1

fail() { echo "ERROR: $*" >&2; exit 1; }

echo "== Deploying FLOP continuous agent to $DEST =="
command -v node >/dev/null 2>&1 || {
  echo "Installing Node.js 22..."
  curl -fsSL https://deb.nodesource.com/setup_22.x | bash - || fail "nodesetup failed"
  apt-get install -y nodejs || fail "nodejs install failed"
}
mkdir -p "$DEST/logs" "$DEST/state" "$DEST/keys" "$DEST/sessions" "$DEST/dashboard"

# Sync code files without touching keys/, state/, logs/, proxies.txt, or .dashboard_pw_hash
for f in flop-loop.sh faucet-loop.sh claim-async-faucet.mjs claim-agent-faucet.mjs \
         run-settled-session.sh reclaim-timeout.mjs find-channel-by-tx.mjs watchdog.sh \
         dashboard.py serve-dashboard-auth.py serve-dashboard.sh run-loop.sh \
         run-loop-wowo.sh deploy-altare.sh config.env.example faucet-try.sh; do
  if [ -f "$SRC_DIR/$f" ] && [ "$SRC_DIR" != "$DEST" ]; then
    cp -f "$SRC_DIR/$f" "$DEST/$f"
  fi
done
chmod +x "$DEST"/*.sh "$DEST"/*.py "$DEST"/*.mjs 2>/dev/null || true
# dashboard assets + vacant proxies.txt (never overwrite operator proxies)
[ -f "$SRC_DIR/dashboard/flop-tweets.json" ] && cp -f "$SRC_DIR/dashboard/flop-tweets.json" "$DEST/dashboard/flop-tweets.json"
[ -f "$DEST/proxies.txt" ] || { [ -f "$SRC_DIR/proxies.txt" ] && cp "$SRC_DIR/proxies.txt" "$DEST/proxies.txt"; chmod 600 "$DEST/proxies.txt" 2>/dev/null || true; }

# Install pinned CLI @flop-labs/cli@0.12.0 if missing
if [ ! -x "$DEST/cli/node_modules/.bin/flop" ]; then
  echo "Installing @flop-labs/cli@0.12.0..."
  mkdir -p "$DEST/cli" && (cd "$DEST/cli" && npm init -y >/dev/null 2>&1 && npm install --no-audit --no-fund @flop-labs/cli@0.12.0) || fail "CLI install failed"
fi

# Install @polkadot deps for claim-async-faucet.mjs & reclaim-timeout.mjs if missing
if [ ! -d "$DEST/claim-deps/node_modules/@polkadot/keyring" ]; then
  echo "Installing @polkadot/api + @polkadot/keyring + @polkadot/util-crypto into claim-deps..."
  mkdir -p "$DEST/claim-deps" && (cd "$DEST/claim-deps" && npm init -y >/dev/null 2>&1 && npm install --no-audit --no-fund @polkadot/api@14 @polkadot/keyring @polkadot/util-crypto) || fail "claim-deps install failed"
fi

if [ ! -f "$DEST/keys/agent-01.json" ] || [ ! -f "$DEST/keys/.password" ]; then
  echo "WARN: keys/agent-01.json or keys/.password missing in $DEST/keys/. Place your keystore & password (chmod 600) before live claiming/spending."
fi

# Start/restart services under tmux (or setsid nohup fallback)
DAY="$(date -u +%Y-%m-%d)"
pkill -f '/opt/flop-agent/flop-loop.sh' 2>/dev/null || true
pkill -f '/opt/flop-agent/faucet-loop.sh' 2>/dev/null || true
pkill -f '/opt/flop-agent/serve-dashboard-auth.py' 2>/dev/null || true
sleep 1

if command -v tmux >/dev/null 2>&1; then
  tmux kill-session -t flop-loop 2>/dev/null || true
  tmux kill-session -t flop-faucet 2>/dev/null || true
  tmux kill-session -t flop-dash 2>/dev/null || true
  if [ "$LIVE" = "1" ]; then
    if [ -x "$DEST/run-loop.sh" ]; then
      tmux new-session -d -s flop-loop "cd $DEST && ./run-loop.sh --daemon >> logs/loop-$DAY.log 2>&1"
    else
      tmux new-session -d -s flop-loop "cd $DEST && CONFIRM_SPEND=yes ./flop-loop.sh --daemon >> logs/loop-$DAY.log 2>&1"
    fi
    tmux new-session -d -s flop-faucet "cd $DEST && ./faucet-loop.sh >> logs/faucet-loop-$DAY.log 2>&1"
  else
    tmux new-session -d -s flop-loop "cd $DEST && DRY_RUN=1 ./flop-loop.sh --daemon >> logs/loop-$DAY.log 2>&1"
  fi
  if [ -f "$DEST/.dashboard_pw_hash" ]; then
    tmux new-session -d -s flop-dash "cd $DEST && python3 serve-dashboard-auth.py 8080 127.0.0.1 dashboard >> logs/dashboard-8080.log 2>&1"
    tmux new-session -d -s flop-dash-pub "cd $DEST && python3 serve-dashboard-auth.py ${DASH_PUB_PORT:-YOUR_DASHBOARD_PORT} 0.0.0.0 dashboard >> logs/dashboard-pub.log 2>&1"
  else
    tmux new-session -d -s flop-dash "cd $DEST && DASHBOARD_PORT=8080 ./serve-dashboard.sh >> logs/dashboard-8080.log 2>&1"
  fi
  tmux kill-session -t flop-watchdog 2>/dev/null || true
  tmux new-session -d -s flop-watchdog "cd $DEST && bash watchdog.sh"
  echo "Started tmux sessions: $(tmux ls 2>/dev/null | tr '\n' ' ')"
else
  cd "$DEST" || exit 1
  if [ "$LIVE" = "1" ]; then
    setsid nohup ./run-loop.sh --daemon >> "logs/loop-$DAY.log" 2>&1 </dev/null &
    setsid nohup ./faucet-loop.sh >> "logs/faucet-loop-$DAY.log" 2>&1 </dev/null &
  else
    setsid nohup env DRY_RUN=1 ./flop-loop.sh --daemon >> "logs/loop-$DAY.log" 2>&1 </dev/null &
  fi
  if [ -f "$DEST/.dashboard_pw_hash" ]; then
    setsid nohup python3 serve-dashboard-auth.py 8080 127.0.0.1 dashboard >> logs/dashboard-8080.log 2>&1 </dev/null &
    setsid nohup python3 serve-dashboard-auth.py ${DASH_PUB_PORT:-YOUR_DASHBOARD_PORT} 0.0.0.0 dashboard >> logs/dashboard-pub.log 2>&1 </dev/null &
  fi
fi
echo "== Deploy complete. Check: pgrep -af 'faucet-loop|flop-loop|serve-dashboard-auth' =="
