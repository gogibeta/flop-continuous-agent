#!/usr/bin/env bash
# watchdog.sh — on-box auto-recovery for the FLOP runner (2026-12-11).
# Runs in its own tmux session "flop-watchdog"; every 60s checks the
# four service sessions and revives any that died, exactly as deployed.
# Also runs the stranded-escrow scan+reclaim hourly.
# A full sandbox restart kills tmux itself — the external 2h health
# check revives everything including this watchdog.
cd /opt/flop-agent || exit 1
mkdir -p logs
log() { echo "$(date -u +%Y-%m-%dT%H:%M:%SZ) watchdog: $*" >> "logs/watchdog-$(date -u +%F).log"; }
ensure() { # name command
  if ! tmux has-session -t "=$1" 2>/dev/null; then
    log "reviving $1"
    tmux new-session -d -s "$1" "$2"
  fi
}
last_reclaim=0
log "started"
while true; do
  ensure flop-loop "cd /opt/flop-agent && bash run-loop.sh --daemon >> logs/loop-\$(date -u +%F).log 2>&1"
  ensure flop-faucet "cd /opt/flop-agent && bash faucet-loop.sh >> logs/faucet-loop-\$(date -u +%F).log 2>&1"
  ensure flop-dash "cd /opt/flop-agent && bash serve-dashboard.sh"
  ensure flop-dash-pub "cd /opt/flop-agent && python3 serve-dashboard-auth.py YOUR_DASHBOARD_PORT 0.0.0.0 dashboard"
  now=$(date +%s)
  if [ $(( now - last_reclaim )) -ge 3600 ]; then
    last_reclaim=$now
    ( flock -w 120 state/known_channels.json.lock timeout 120 node find-channel-by-tx.mjs --scan >/dev/null 2>&1; flock -w 120 state/known_channels.json.lock timeout 120 node reclaim-timeout.mjs --live >> "logs/watchdog-$(date -u +%F).log" 2>&1 ) &
  fi
  sleep 60
done
