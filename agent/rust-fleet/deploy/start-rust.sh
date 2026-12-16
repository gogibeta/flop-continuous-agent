#!/usr/bin/env bash
# Start Rust fleet (idempotent): flop-rust daemon + dashboards + rust watchdog.
set -u
BIN=/opt/flop-rust/flop-fleetd
cd /opt/flop-agent || exit 1
ensure() { tmux has-session -t "=$1" 2>/dev/null || tmux new-session -d -s "$1" "$2"; }
ensure flop-rust "cd /opt/flop-agent && [ -f /opt/flop-rust/rpc-env.sh ] && . /opt/flop-rust/rpc-env.sh; CONFIRM_SPEND=yes $BIN run --root /opt --confirm-spend >> logs/flop-rust-\$(date -u +%F).log 2>&1"
ensure flop-dash "cd /opt/flop-agent && $BIN dashboard --root /opt --port 8080 --bind 127.0.0.1 >> logs/dashboard-8080.log 2>&1"
ensure flop-dash-pub "cd /opt/flop-agent && $BIN dashboard --root /opt --port 27117 --bind 0.0.0.0 >> logs/dashboard-27117.log 2>&1"
ensure flop-watchdog "cd /opt/flop-agent && FLOP_RUST_MODE=1 FLOP_FLEETD_BIN=$BIN $BIN watchdog --execute --root /opt >> logs/watchdog-rust-\$(date -u +%F).log 2>&1"
tmux ls 2>/dev/null | grep -E 'flop-rust|flop-dash|flop-watchdog' || true
