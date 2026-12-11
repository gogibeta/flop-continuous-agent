#!/usr/bin/env bash
# watchdog.sh — on-box auto-recovery for the FLOP runner (2026-12-11).
# Adapted from the friend's version in the repo (agent/watchdog.sh):
# the friend's flop-dash used the plain serve-dashboard.sh (no auth)
# and flop-dash-pub used a YOUR_DASHBOARD_PORT placeholder — this copy
# uses the AUTH server on both ports, matching how wowo actually runs.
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
  ensure flop-dash "cd /opt/flop-agent && python3 serve-dashboard-auth.py 8080 127.0.0.1 dashboard"
  ensure flop-dash-pub "cd /opt/flop-agent && python3 serve-dashboard-auth.py 27117 0.0.0.0 dashboard"
  now=$(date +%s)
  if [ $(( now - last_reclaim )) -ge 3600 ]; then
    last_reclaim=$now
    # MISTAKES #43: the scan and the reclaim both read+write
    # state/known_channels.json. Run them under one flock so they cannot
    # clobber the loop's reclaim or the wrapper's channel recording
    # (a lost update strands escrow). Lock file is the SAME one the loop
    # and the wrapper use: /opt/flop-agent/state/known_channels.lock.
    ( flock -w 120 /opt/flop-agent/state/known_channels.lock -c "timeout 120 node find-channel-by-tx.mjs --scan >/dev/null 2>&1; timeout 120 node reclaim-timeout.mjs --live" >> "logs/watchdog-$(date -u +%F).log" 2>&1 ) &
  fi
  sleep 60
done
