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
last_reclaim=0
log "started"
while true; do
  # Agent-01 services (dashboard is agent-01-only).
  ensure flop-loop "cd /opt/flop-agent && bash run-loop.sh --daemon >> logs/loop-\$(date -u +%F).log 2>&1"
  ensure flop-faucet "cd /opt/flop-agent && bash faucet-loop.sh >> logs/faucet-loop-\$(date -u +%F).log 2>&1"
  ensure flop-dash "cd /opt/flop-agent && python3 serve-dashboard-auth.py 8080 127.0.0.1 dashboard"
  ensure flop-dash-pub "cd /opt/flop-agent && python3 serve-dashboard-auth.py 27117 0.0.0.0 dashboard"
  # Agents 02-10: revive each agent's own loop + faucet.
  for N in 02 03 04 05 06 07 08 09 10; do
    ensure "flop-loop-$N" "cd /opt/flop-agent-$N && bash run-loop.sh --daemon >> logs/loop-\$(date -u +%F).log 2>&1"
    ensure "flop-faucet-$N" "cd /opt/flop-agent-$N && bash faucet-loop.sh >> logs/faucet-loop-\$(date -u +%F).log 2>&1"
  done
  now=$(date +%s)
  if [ $(( now - last_reclaim )) -ge 3600 ]; then
    last_reclaim=$now
    # MISTAKES #43: the scan and the reclaim both read+write
    # state/known_channels.json. Run them under one flock so they cannot
    # clobber the loop's reclaim or the wrapper's channel recording
    # (a lost update strands escrow). Each agent uses its OWN lock file.
    # MISTAKES #51: previously only agent-01 was scanned. Now every
    # agent gets its own scan+reclaim.
    # 13 Dec 2026: the scan must run even when known_channels.json is
    # empty — that is exactly the stranded case (agent-06 opened a
    # 1.48 FLOP channel, wrapper session.json/stderr were empty and
    # flopscan-txs-after.json was 0 bytes during an Era-T flap, so no
    # channel id was ever recorded; gating the scan on a non-empty
    # known list meant it could never be recovered). Sequential, not
    # parallel: the box is heavily loaded and 10 concurrent node scans
    # spike it. Max 10 recent opens is enough to catch a lost channel
    # within the hour it was opened.
    for D in /opt/flop-agent /opt/flop-agent-02 /opt/flop-agent-03 /opt/flop-agent-04 /opt/flop-agent-05 /opt/flop-agent-06 /opt/flop-agent-07 /opt/flop-agent-08 /opt/flop-agent-09 /opt/flop-agent-10; do
      flock -w 120 "$D/state/known_channels.lock" -c "cd $D && timeout 120 node find-channel-by-tx.mjs --scan '' 10 2>/dev/null; timeout 120 node reclaim-timeout.mjs --live 2>/dev/null" >> "logs/watchdog-$(date -u +%F).log" 2>&1
    done
  fi
  sleep 60
done
