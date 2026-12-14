#!/usr/bin/env bash
# watchdog.sh — on-box auto-recovery for the FLOP runner (2026-12-11).
# Adapted from the friend's version in the repo (agent/watchdog.sh):
# the friend's flop-dash used the plain serve-dashboard.sh (no auth)
# and flop-dash-pub used a YOUR_DASHBOARD_PORT placeholder — this copy
# uses the AUTH server on both ports, matching how wowo actually runs.
# Runs in its own tmux session "flop-watchdog"; every 60s checks the
# service sessions and revives any that died, exactly as deployed.
# Also runs the stranded-escrow scan+reclaim hourly.
# A full sandbox restart kills tmux itself — the external 2h health
# check revives everything including this watchdog.
#
# MISTAKES #51: this watchdog previously covered agent-01 ONLY (it
# hardcoded cd /opt/flop-agent and revived only flop-loop, flop-faucet,
# flop-dash, flop-dash-pub). Agents 02-10 had no auto-revival at all —
# if any flop-loop-0X / flop-faucet-0X died, nothing revived it. The
# 02-10 copies of this file were byte-identical agent-01 copies that
# would have revived agent-01's sessions, not their own. Now a SINGLE
# watchdog (agent-01's) covers all 10 agents: it revives every agent's
# loop + faucet, and runs the hourly scan+reclaim per agent that has
# tracked channels, each under that agent's own lock. Only agent-01
# runs a dashboard, so flop-dash / flop-dash-pub stay agent-01-only.
cd /opt/flop-agent || exit 1
mkdir -p logs
log() { echo "$(date -u +%Y-%m-%dT%H:%M:%SZ) watchdog: $*" >> "logs/watchdog-$(date -u +%F).log"; }
ensure() { # name command
  if ! tmux has-session -t "=$1" 2>/dev/null; then
    log "reviving $1"
    tmux new-session -d -s "$1" "$2"
  fi
}
ensure_faucet() { # session dir
  # Heartbeat file is state/faucet_loop_active (epoch, rewritten by
  # faucet-loop.sh sleep_heartbeat + every cycle). This previously
  # checked state/faucet_heartbeat, which nothing writes: mt stayed
  # 0, the stale branch never fired, and hung faucet loops were
  # never restarted (no churn either — the mt>0 guard saved us).
  local name="$1" dir="$2" hb="$2/state/faucet_loop_active" age=999999 mt now
  if tmux has-session -t "=$name" 2>/dev/null; then
    mt="$(stat -c %Y "$hb" 2>/dev/null || echo 0)"; now="$(date +%s)"
    case "$mt" in (*[!0-9]*|'') mt=0;; esac
    age=$(( now - mt ))
    if [ "$mt" -gt 0 ] && [ "$age" -gt 600 ]; then
      log "faucet $name heartbeat stale ${age}s — restarting faucet session only"
      tmux kill-session -t "=$name" 2>/dev/null || true
    else
      return 0
    fi
  fi
  log "reviving $name"
  tmux new-session -d -s "$name" "cd $dir && bash faucet-loop.sh >> logs/faucet-loop-\$(date -u +%F).log 2>&1"
}
ensure_sniper() {
  # fee-sniper writes state/fee_sniper_heartbeat every poll (~30s).
  # A wedged sniper (session alive, heartbeat stale >300s) is
  # restarted; a missing heartbeat (first start) never kills it.
  local hb="/opt/flop-agent/state/fee_sniper_heartbeat" mt now age
  if tmux has-session -t "=flop-fee-sniper" 2>/dev/null; then
    mt="$(stat -c %Y "$hb" 2>/dev/null || echo 0)"; now="$(date +%s)"
    case "$mt" in (*[!0-9]*|'') mt=0;; esac
    age=$(( now - mt ))
    if [ "$mt" -gt 0 ] && [ "$age" -gt 300 ]; then
      log "fee-sniper heartbeat stale ${age}s — restarting sniper session only"
      tmux kill-session -t "=flop-fee-sniper" 2>/dev/null || true
    else
      return 0
    fi
  fi
  log "reviving flop-fee-sniper"
  tmux new-session -d -s "flop-fee-sniper" "cd /opt/flop-agent && bash fee-sniper.sh >> logs/fee-sniper-\$(date -u +%F).log 2>&1"
}
run_hourly_scan_reclaim() {
  # Background + own flock: a slow 10-agent scan must never block the
  # 60s revival loop. Sequential per agent to bound host load. Errors
  # are logged, never suppressed. Scan runs even with empty known list
  # (the stranded-unrecorded-channel case) and checks 30 recent opens.
  (
    flock -n 9 || { log "hourly scan/reclaim already running — skipping"; exit 0; }
    for D in /opt/flop-agent /opt/flop-agent-02 /opt/flop-agent-03 /opt/flop-agent-04 /opt/flop-agent-05 /opt/flop-agent-06 /opt/flop-agent-07 /opt/flop-agent-08 /opt/flop-agent-09 /opt/flop-agent-10; do
      log "hourly scan/reclaim $D"
      flock -w 30 "$D/state/known_channels.lock" -c \
        "cd $D && timeout 120 node find-channel-by-tx.mjs --scan '' 30; echo scan_exit=\$?; timeout 180 node reclaim-timeout.mjs --live; echo reclaim_exit=\$?" \
        >> "logs/watchdog-$(date -u +%F).log" 2>&1 \
        || log "hourly scan/reclaim $D lock/timeout failure"
    done
    log "hourly scan/reclaim done"
  ) 9>"logs/watchdog-reclaim.lock" &
}
last_reclaim=0
log "started"
while true; do
  # Fee-dip sniper (13 Dec 2026): ONE fleet-wide early-wake poller,
  # agent-01's copy only. It never spends; it touches
  # state/fee_dip_trigger for one low-balance/reclaim loop at a time
  # when the fee dips. Revived here like every other service.
  ensure_sniper
  ensure flop-loop "cd /opt/flop-agent && bash run-loop.sh --daemon >> logs/loop-\$(date -u +%F).log 2>&1"
  ensure_faucet flop-faucet /opt/flop-agent
  ensure flop-dash "cd /opt/flop-agent && python3 serve-dashboard-auth.py 8080 127.0.0.1 dashboard"
  ensure flop-dash-pub "cd /opt/flop-agent && python3 serve-dashboard-auth.py 27117 0.0.0.0 dashboard"
  for N in 02 03 04 05 06 07 08 09 10; do
    ensure "flop-loop-$N" "cd /opt/flop-agent-$N && bash run-loop.sh --daemon >> logs/loop-\$(date -u +%F).log 2>&1"
    ensure_faucet "flop-faucet-$N" "/opt/flop-agent-$N"
  done
  now=$(date +%s)
  if [ $(( now - last_reclaim )) -ge 3600 ]; then
    last_reclaim=$now
    run_hourly_scan_reclaim
  fi
  sleep 60
done
