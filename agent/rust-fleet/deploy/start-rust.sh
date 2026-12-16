#!/usr/bin/env bash
# Start Rust fleet (idempotent): daemon + dashboards + watchdog.
# Env: FLEET_ROOT (default /opt), AGENT_COUNT (cap; existing dirs
# discovered), DASHBOARD_PORT (8080), DASHBOARD_PUBLIC_PORT (27117).
set -u
ROOT="${FLEET_ROOT:-/opt}"
BIN="$ROOT/flop-rust/flop-fleetd"
A1="$ROOT/flop-agent"
DP="${DASHBOARD_PORT:-8080}"; PP="${DASHBOARD_PUBLIC_PORT:-27117}"
cd "$A1" || exit 1
ensure() { tmux has-session -t "=$1" 2>/dev/null || tmux new-session -d -s "$1" "$2"; }
ensure flop-rust "cd $A1 && [ -f $ROOT/flop-rust/rpc-env.sh ] && . $ROOT/flop-rust/rpc-env.sh; [ -f $ROOT/flop-rust/prompt-gen-env.sh ] && . $ROOT/flop-rust/prompt-gen-env.sh; AGENT_COUNT=${AGENT_COUNT:-} DASHBOARD_PORT=$DP DASHBOARD_PUBLIC_PORT=$PP CONFIRM_SPEND=yes $BIN run --root $ROOT --confirm-spend >> logs/flop-rust-\$(date -u +%F).log 2>&1"
ensure flop-dash "cd $A1 && AGENT_COUNT=${AGENT_COUNT:-} $BIN dashboard --root $ROOT --port $DP --bind 127.0.0.1 >> logs/dashboard-$DP.log 2>&1"
ensure flop-dash-pub "cd $A1 && AGENT_COUNT=${AGENT_COUNT:-} $BIN dashboard --root $ROOT --port $PP --bind 0.0.0.0 >> logs/dashboard-$PP.log 2>&1"
ensure flop-watchdog "cd $A1 && AGENT_COUNT=${AGENT_COUNT:-} DASHBOARD_PORT=$DP DASHBOARD_PUBLIC_PORT=$PP FLOP_RUST_MODE=1 FLOP_FLEETD_BIN=$BIN $BIN watchdog --execute --root $ROOT >> logs/watchdog-rust-\$(date -u +%F).log 2>&1"
tmux ls 2>/dev/null | grep -E 'flop-rust|flop-dash|flop-watchdog' || true
