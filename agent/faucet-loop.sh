#!/usr/bin/env bash
# Dedicated faucet shooter — the fix for the 9 Dec rate bug.
#
# BUG (found 9 Dec 11:09 IST, user: "no faucet claim, still find the bug"):
# the faucet shot lived inside flop-loop.sh's ~2-minute cycle, so we only
# knocked ~30 times/hour while the faucet itself says "retry in 30 s"
# (its retry_after_seconds is 26-34 s). The browser tool that got a grant
# polls every 8-14 s. We were 4x slower than the faucet's own pace, so
# the queue's brief openings were grabbed by faster claimants.
#
# This loop is the ONLY CLI shooter now. It fires every ~30 s, honouring
# the faucet's own retry_after, and flop-loop.sh skips its method (b) CLI
# shot while this loop is alive (state/faucet_loop_active < 120 s old).
# Method (a) 2-step room+POST still runs in flop-loop.sh every 30 min.
#
# PROXY ROTATION (added 9 Dec 13:40 IST, user: try all proxies, integrate
# the ones that work, keep trying with all of them):
# when the direct egress IP is 429-locked ("This IP funded recently"),
# the loop shoots the SAME claim through ProxyScrape proxies in
# round-robin from $BASE_DIR/proxies.txt (box-only, mode 600 — NEVER in
# the repo; it holds the proxy password). The proxy is used ONLY for the
# faucet claim shot and ONLY while the direct IP is locked. It is never
# used for limits/balance/offers checks — those stay direct. The proxy
# env vars are set only around the single CLI faucet request (env prefix)
# and never leak into the rest of the script. A proxy 429 just moves to
# the next proxy; a proxy 503 means the queue is full, not locked.
# When the direct lock lifts, the loop goes back to direct automatically.
# If no proxies file exists, the loop idles until the direct lock lifts.
#
# Safety: on a direct 429 it honours the faucet's own retry_after
# (the IP lock has a fixed expiry; repeated hits do not extend it),
# a grant records state/last_grant and sleeps 24 h (the grant cooldown),
# then resumes. Never shoots during a recorded grant cooldown or a
# faucet_blocked_until written by the main loop.
#
# Run in tmux:  tmux new-session -d -s flop-faucet "cd /opt/flop-agent && ./faucet-loop.sh"
# Logs: logs/faucet-loop-YYYY-MM-DD.log (filename recomputed per shot).
# Master copy lives in ~/workspace/flop-testnet/continuous-agent/;
# the wowo copy at /opt/flop-agent/faucet-loop.sh must stay identical.
set -u
cd /opt/flop-agent || exit 1
BASE_DIR="/opt/flop-agent"
STATE_DIR="$BASE_DIR/state"
LOG_DIR="$BASE_DIR/logs"
PROXY_FILE="$BASE_DIR/proxies.txt"
PW="$(cat "$BASE_DIR/keys/.password")"
ADDR="5GFHARePp7CYxK4yiC8b4nK5U56TekeCBBZJV88gUAPXD3PJ"
CLI="$BASE_DIR/cli/node_modules/.bin/flop"
GRANT_COOLDOWN=86400

now_epoch() { date -u +%s; }
state_get() { cat "$STATE_DIR/$1" 2>/dev/null || echo ""; }
state_put() { printf '%s' "$2" > "$STATE_DIR/$1"; }

log() { # $1=line -> append to today's log with a UTC timestamp
  local day; day="$(date -u +%Y-%m-%d)"
  echo "{\"ts\": \"$(date -u +%Y-%m-%dT%H:%M:%SZ)\", \"msg\": \"$1\"}" >> "$LOG_DIR/faucet-loop-$day.log"
}

# proxy_next: next proxy line from proxies.txt, round-robin via state/proxy_index.
# Prints "user:pass@ip:port" or nothing when the file is missing/empty.
proxy_next() {
  [ -s "$PROXY_FILE" ] || return 1
  local count; count="$(wc -l < "$PROXY_FILE")"
  [ "$count" -gt 0 ] || return 1
  local idx; idx="$(state_get proxy_index)"
  [ -z "$idx" ] && idx=0
  idx=$(( idx % count ))
  state_put proxy_index "$(( idx + 1 ))"
  sed -n "$(( idx + 1 ))p" "$PROXY_FILE" | tr -d '\r'
}

log "faucet-loop: started — dedicated CLI shooter, ~30s cadence (fix for 9 Dec rate bug)"

while true; do
  NOW="$(now_epoch)"

  # Respect a recorded grant (24h cooldown), whoever recorded it.
  GRANT="$(state_get last_grant)"
  if [ -n "$GRANT" ]; then
    NEXT=$(( GRANT + GRANT_COOLDOWN ))
    if [ "$NOW" -lt "$NEXT" ]; then
      log "faucet-loop: grant cooldown until $(date -u -d "@$NEXT" +%Y-%m-%dT%H:%M:%SZ) — sleeping"
      sleep 3600; continue
    fi
  fi

  # Respect a block written by the main loop (e.g. its 403 backoff).
  BLOCKED="$(state_get faucet_blocked_until)"
  if [ -n "$BLOCKED" ] && [ "$NOW" -lt "$BLOCKED" ]; then
    sleep $(( BLOCKED - NOW > 60 ? 60 : BLOCKED - NOW )); continue
  fi

  # Mark ourselves alive so flop-loop.sh skips its own CLI shot.
  state_put faucet_loop_active "$NOW"

  # Choose the path: direct, unless the direct IP is locked and a proxy
  # pool exists — then the claim goes through the next proxy in rotation.
  # The proxy is claim-only, lock-only; nothing else ever uses it.
  DIRECT_BLOCKED="$(state_get faucet_direct_blocked_until)"
  PROXY=""
  if [ -n "$DIRECT_BLOCKED" ] && [ "$NOW" -lt "$DIRECT_BLOCKED" ]; then
    PROXY="$(proxy_next || true)"
    if [ -z "$PROXY" ]; then
      # Direct IP locked and no proxy pool — idle until the lock lifts
      # instead of burning direct 429s (the old fixed-30-min bug).
      sleep $(( DIRECT_BLOCKED - NOW > 60 ? 60 : DIRECT_BLOCKED - NOW )); continue
    fi
  fi

  if [ -n "$PROXY" ]; then
    VIA="proxy $(echo "$PROXY" | cut -d@ -f2)"
    OUT="$(FLOP_PW="$PW" env HTTPS_PROXY="http://$PROXY" HTTP_PROXY="http://$PROXY" "$CLI" --network testnet --keystore "$BASE_DIR/keys/agent-01.json" --password-env FLOP_PW faucet request --json "$ADDR" 2>&1)"
  else
    VIA="direct"
    OUT="$(FLOP_PW="$PW" "$CLI" --network testnet --keystore "$BASE_DIR/keys/agent-01.json" --password-env FLOP_PW faucet request --json "$ADDR" 2>&1)"
  fi
  NOW="$(now_epoch)"
  SUMMARY="$(echo "$OUT" | python3 -c "import json,sys; d=json.load(sys.stdin); print('ok=', d.get('ok'), 'status=', d.get('status'), 'reason=', d.get('reason'), 'retry_after=', d.get('retry_after_seconds'))" 2>/dev/null || echo "$OUT" | head -c 200)"
  log "faucet-loop: shot [$VIA] $SUMMARY"
  state_put last_faucet_result "dedicated loop [$VIA]: $SUMMARY"
  echo "cycle shot [$VIA]: $OUT" >> "$LOG_DIR/faucet-raw-$(date -u +%Y-%m-%d).log"

  # Grant: ok:true AND status 200 (strict — error bodies mention "grant").
  if echo "$OUT" | grep -q '"ok": *true' && echo "$OUT" | grep -q '"status": *200'; then
    state_put last_grant "$NOW"
    state_put last_faucet_result "GRANT LANDED via dedicated faucet-loop [$VIA]"
    log "faucet-loop: GRANT LANDED [$VIA] — 24h cooldown starts, sleeping"
    sleep "$GRANT_COOLDOWN"; continue
  fi

  if echo "$OUT" | grep -qiE '429|ip_cooldown|ip funded'; then
    if [ "$VIA" = "direct" ]; then
      # Honour the faucet's own retry_after: the IP lock has a FIXED expiry
      # and repeated hits do NOT extend it — 9 Dec the countdown fell
      # 1229 -> 1136 -> 990 min across three 429s, all pointing at the same
      # ~22:31 UTC lift. Record the direct lock and switch to proxy
      # rotation; do NOT idle — the proxies are different IPs.
      RA429="$(echo "$OUT" | python3 -c "import json,sys; print(json.load(sys.stdin).get('retry_after_seconds') or 0)" 2>/dev/null || echo 0)"
      [ "$RA429" -lt 1800 ] && RA429=1800
      [ "$RA429" -gt 86400 ] && RA429=86400
      state_put faucet_direct_blocked_until "$(( NOW + RA429 ))"
      log "faucet-loop: direct 429/ip_cooldown — honouring faucet retry_after ${RA429}s, switching to proxy rotation until the direct lock lifts"
    else
      # This proxy IP is locked (or the proxy failed) — just move to the
      # next proxy next cycle. Never extend the direct lock from a proxy 429.
      log "faucet-loop: proxy [$VIA] also 429 — trying the next proxy next cycle"
    fi
    continue
  fi

  if echo "$OUT" | grep -qi 'agent_spend_missing\|"status": *403'; then
    # The spend gate is per-agent, not per-IP: it blocks every path.
    state_put faucet_blocked_until "$(( NOW + 300 ))"
    log "faucet-loop: 403 agent_spend_missing [$VIA] — sleeping 5 min (gate re-checked every shot)"
    sleep 300; continue
  fi

  RA="$(echo "$OUT" | python3 -c "import json,sys; print(json.load(sys.stdin).get('retry_after_seconds') or 30)" 2>/dev/null || echo 30)"
  # Clamp to the faucet's own pace: never faster than 20 s, never slower than 60 s.
  [ "$RA" -lt 20 ] && RA=20
  [ "$RA" -gt 60 ] && RA=60
  sleep "$RA"
done
