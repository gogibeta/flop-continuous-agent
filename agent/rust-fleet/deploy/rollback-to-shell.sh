#!/usr/bin/env bash
# ONE-COMMAND ROLLBACK (legacy shell loops; dashboard stays the
# Rust login server — the old serve-dashboard-auth.py is retired):
# stop Rust fleet, restart shell tmux fleet for EXISTING agent dirs.
# State files are format-compatible; shell resumes from Rust-written state.
# Never run while a session is settling if avoidable (check fee/logs first).
set -u
echo "rollback: stopping rust watchdog first (no revival races)"
tmux kill-session -t =flop-watchdog 2>/dev/null || true
sleep 1
for s in flop-rust flop-dash flop-dash-pub; do tmux kill-session -t "=$s" 2>/dev/null || true; done
# wait for daemon flocks to release
for i in $(seq 1 30); do
  if flock -n /opt/flop-fleetd.lock true 2>/dev/null; then break; fi
  sleep 1
done
echo "rollback: starting shell fleet"
cd /opt/flop-agent || exit 1
ensure() { tmux has-session -t "=$1" 2>/dev/null || tmux new-session -d -s "$1" "$2"; }
ensure flop-fee-sniper "cd /opt/flop-agent && bash fee-sniper.sh >> logs/fee-sniper-\$(date -u +%F).log 2>&1"
ensure flop-loop "cd /opt/flop-agent && bash run-loop.sh --daemon >> logs/loop-\$(date -u +%F).log 2>&1"
ensure flop-faucet "cd /opt/flop-agent && bash faucet-loop.sh >> logs/faucet-loop-\$(date -u +%F).log 2>&1"
ensure flop-dash "cd /opt/flop-agent && /opt/flop-rust/flop-fleetd dashboard --root /opt --port ${DASHBOARD_PORT:-8080} --bind 127.0.0.1 >> logs/dashboard.log 2>&1"
ensure flop-dash-pub "cd /opt/flop-agent && /opt/flop-rust/flop-fleetd dashboard --root /opt --port ${DASHBOARD_PUBLIC_PORT:-27117} --bind 0.0.0.0 >> logs/dashboard-pub.log 2>&1"
for D in /opt/flop-agent-*; do
  [ -d "$D" ] || continue
  N="${D##*-}"
  ensure "flop-loop-$N" "cd $D && bash run-loop.sh --daemon >> logs/loop-\$(date -u +%F).log 2>&1"
  ensure "flop-faucet-$N" "cd $D && bash faucet-loop.sh >> logs/faucet-loop-\$(date -u +%F).log 2>&1"
done
ensure flop-watchdog "bash /opt/flop-agent/watchdog.sh 2>&1 | tee -a /opt/flop-agent/logs/watchdog.log"
sleep 3
tmux ls 2>/dev/null | wc -l
tmux ls 2>/dev/null
