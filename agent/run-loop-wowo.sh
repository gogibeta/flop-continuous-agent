#!/usr/bin/env bash
# wowo wrapper: correct paths for /opt/flop-agent (no systemd on Altare).
# Full-auto CONTINUOUS mode, set by user 9 Dec 03:12 IST:
# - No windows: every cycle (30s) takes ONE faucet shot, scans offers
#   and tries a voucher session whenever an opportunity appears. Method (a)
#   2-step room+POST at most once per 30 min; CLI shot once per cycle.
#   After a grant, 24h cooldown (enforced in flop-loop.sh via last_grant).
#   403 agent_spend_missing only backs off 5 min, then polling resumes
#   (the faucet alternates 503 busy with 403; a 403 is NOT a permanent
#   block — verified 9 Dec 03:50 IST, a 403 at 22:00 was followed by a
#   503 on a manual shot).
# - voucher earning: CONFIRM_SPEND=yes, at most TWELVE sessions per UTC day
#   (raised 2 -> 12, 10 Dec 2026, user "do it all — max earning"),
#   catalog 14B pick first, then live-pick 4b force if escrow <= 1.5 FLOP
#   and open fee <= 1.0, else cheapest flopmesh offer <= 1.5 FLOP.
#   Balance must cover escrow+fee+1.2 reserve (pre-check never removed).
export FLOP_DIR=/opt/flop-agent
export AGENT=5Fzp5JkTSJHCneHdZrKNvxs3LCxwuwgjhWpsTDWVm2GraPDJ
export DID=did:key:z6MkrANh2s5ZQy15SfzhDk2zRC4w2M14UvZV58bM54MTaGAT
export KEYSTORE=/opt/flop-agent/keys/agent-01.json
export PASSWORD_FILE=/opt/flop-agent/keys/.password
export CLI=/opt/flop-agent/cli/node_modules/.bin/flop
export CLAIM_SCRIPT=/opt/flop-agent/claim-agent-faucet.mjs
export SETTLED_WRAPPER=/opt/flop-agent/run-settled-session.sh
export DASHBOARD_PORT=8080
export LOOP_INTERVAL_SECS=30
export FAUCET_TRY_INTERVAL_SECS=60
export CONFIRM_SPEND=yes
export SPEND_MAX_ESCROW_FLOP=1.5
export MAX_SPENDS_PER_DAY=24
export SPEND_METHOD=offer
export FEE_MAX_FLOP=1.0
export MIN_FREE_RESERVE_FLOP=0.3
# Chain RPC: the network's own wss://testnet.flop.network 429s
# ("Too many connections") from wowo's shared Altare egress IP —
# verified 10 Dec 2026. PublicNode's public testnet RPC works from
# wowo (WS open 0.11s, 27 peers). All chain reads (CLI --rpc,
# reclaim-timeout.mjs, find-channel-by-tx.mjs) use this.
export FLOP_RPC_URL=wss://flop-testnet-rpc.publicnode.com
cd /opt/flop-agent || exit 1
exec ./flop-loop.sh "$@"
