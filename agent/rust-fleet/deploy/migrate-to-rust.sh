#!/usr/bin/env bash
# Migrate shell fleet -> Rust fleet. Safe order: watchdog first (no
# revival), then sniper/loops/faucets/dashboards, verify no session
# process, then start Rust (flocks prove single owner).
set -u
if pgrep -f "run-settled-session" >/dev/null; then
  echo "ABORT: session wrapper running — never stop mid-session"; exit 1
fi
echo "migrate: killing shell watchdog"
tmux kill-session -t =flop-watchdog 2>/dev/null || true
sleep 2
for s in flop-fee-sniper flop-loop flop-faucet flop-dash flop-dash-pub \
  flop-loop-02 flop-faucet-02 flop-loop-03 flop-faucet-03 flop-loop-04 flop-faucet-04 \
  flop-loop-05 flop-faucet-05 flop-loop-06 flop-faucet-06 flop-loop-07 flop-faucet-07 \
  flop-loop-08 flop-faucet-08 flop-loop-09 flop-faucet-09 flop-loop-10 flop-faucet-10; do
  tmux kill-session -t "=$s" 2>/dev/null || true
done
sleep 3
# orphan node bridges from killed loops (claim/reclaim children) — wait, do not kill blindly
for i in $(seq 1 20); do
  n=$(pgrep -fc "claim-async-faucet|reclaim-timeout" || true)
  echo "bridge children remaining: $n"
  [ "$n" = "0" ] && break
  sleep 3
done
echo "migrate: starting rust"
bash /opt/flop-rust/start-rust.sh
