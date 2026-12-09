#!/usr/bin/env bash
# Dedicated faucet shooter - proxy-aware pacing & cooldown tracking.
#
# Updates (9 Dec 2026):
# - Tracks per-proxy cooldowns in state/proxy_cooldowns.json so 429-locked
#   proxies (24h) and dead/timed-out proxies (15m) are skipped automatically.
# - When rotating through healthy distinct proxy IPs, paces at ~4-6s per shot
#   across the pool (~12 shots/min total, while each IP is only hit ~once per
#   7+ min) instead of sleeping 30s per shot across 100 IPs.
# - Wraps CLI calls in `timeout 25` so hanging proxies cannot stall the loop.
# - Passes monotonic --nonce to `flop faucet request`.
# - Preserves strict proxy isolation: proxies are claim-only, lock-only.
set -u
cd /opt/flop-agent || exit 1
BASE_DIR="/opt/flop-agent"
STATE_DIR="$BASE_DIR/state"
LOG_DIR="$BASE_DIR/logs"
PROXY_FILE="$BASE_DIR/proxies.txt"
COOLDOWN_FILE="$STATE_DIR/proxy_cooldowns.json"
PW="$(cat "$BASE_DIR/keys/.password")"
ADDR="5GFHARePp7CYxK4yiC8b4nK5U56TekeCBBZJV88gUAPXD3PJ"
CLI="$BASE_DIR/cli/node_modules/.bin/flop"
GRANT_COOLDOWN=86400
PROXY_PACE_SECS="${PROXY_PACE_SECS:-4}"

now_epoch() { date -u +%s; }
state_get() { cat "$STATE_DIR/$1" 2>/dev/null || echo ""; }
state_put() { printf '%s' "$2" > "$STATE_DIR/$1"; }

log() {
  local day; day="$(date -u +%Y-%m-%d)"
  echo "{\"ts\": \"$(date -u +%Y-%m-%dT%H:%M:%SZ)\", \"msg\": \"$1\"}" >> "$LOG_DIR/faucet-loop-$day.log"
}

next_nonce() {
  local now_ms last
  now_ms=$(( $(date -u +%s) * 1000 ))
  last="$(state_get last_faucet_nonce)"
  if [[ "$last" =~ ^[0-9]+$ ]] && [ "$now_ms" -le "$last" ]; then
    now_ms=$(( last + 1 ))
  fi
  state_put last_faucet_nonce "$now_ms"
  printf '%s' "$now_ms"
}

# Pick next healthy proxy (not in cooldown) round-robin.
# Prints proxy string on stdout (exit 0), or min remaining cooldown secs (exit 1).
proxy_pick_healthy() {
  [ -s "$PROXY_FILE" ] || return 2
  python3 - "$PROXY_FILE" "$COOLDOWN_FILE" "$STATE_DIR/proxy_index" "$(now_epoch)" << 'PY'
import json, sys, os

proxy_file, cd_file, idx_file, now_s = sys.argv[1], sys.argv[2], sys.argv[3], int(sys.argv[4])
with open(proxy_file, 'r', encoding='utf-8', errors='ignore') as f:
    proxies = [line.strip().rstrip('\r') for line in f if line.strip()]
if not proxies:
    sys.exit(2)

try:
    with open(cd_file, 'r', encoding='utf-8') as f:
        cd = json.load(f)
    if not isinstance(cd, dict):
        cd = {}
except Exception:
    cd = {}

# Prune expired
cd = {k: v for k, v in cd.items() if isinstance(v, dict) and int(v.get('until', 0)) > now_s}
try:
    with open(cd_file, 'w', encoding='utf-8') as f:
        json.dump(cd, f)
except Exception:
    pass

try:
    with open(idx_file, 'r', encoding='utf-8') as f:
        idx = int(f.read().strip() or '0')
except Exception:
    idx = 0

n = len(proxies)
min_rem = None
for offset in range(n):
    i = (idx + offset) % n
    p = proxies[i]
    host = p.split('@', 1)[-1]
    entry = cd.get(host)
    if entry and int(entry.get('until', 0)) > now_s:
        rem = int(entry['until']) - now_s
        if min_rem is None or rem < min_rem:
            min_rem = rem
        continue
    with open(idx_file, 'w', encoding='utf-8') as f:
        f.write(str((i + 1) % n))
    print(p)
    sys.exit(0)

print(min_rem if min_rem is not None else 60)
sys.exit(1)
PY
}

proxy_cool() { # $1=host(ip:port) $2=secs $3=reason
  local until=$(( $(now_epoch) + $2 ))
  python3 - "$COOLDOWN_FILE" "$1" "$until" "$3" "$(now_epoch)" << 'PY'
import json, sys
cd_file, host, until, reason, now_s = sys.argv[1], sys.argv[2], int(sys.argv[3]), sys.argv[4], int(sys.argv[5])
try:
    with open(cd_file, 'r', encoding='utf-8') as f:
        cd = json.load(f)
    if not isinstance(cd, dict):
        cd = {}
except Exception:
    cd = {}
cd = {k: v for k, v in cd.items() if isinstance(v, dict) and int(v.get('until', 0)) > now_s}
cd[host] = {"until": until, "reason": reason}
with open(cd_file, 'w', encoding='utf-8') as f:
    json.dump(cd, f)
PY
}

log "faucet-loop: started - proxy-cooldown-aware shooter (${PROXY_PACE_SECS}s proxy cadence)"

while true; do
  NOW="$(now_epoch)"

  # Respect a recorded grant (24h cooldown).
  GRANT="$(state_get last_grant)"
  if [ -n "$GRANT" ]; then
    NEXT=$(( GRANT + GRANT_COOLDOWN ))
    if [ "$NOW" -lt "$NEXT" ]; then
      log "faucet-loop: grant cooldown until $(date -u -d "@$NEXT" +%Y-%m-%dT%H:%M:%SZ) - sleeping"
      sleep 3600; continue
    fi
  fi

  # Respect a block written by the main loop (e.g. 403 backoff).
  BLOCKED="$(state_get faucet_blocked_until)"
  if [ -n "$BLOCKED" ] && [ "$NOW" -lt "$BLOCKED" ]; then
    sleep $(( BLOCKED - NOW > 60 ? 60 : BLOCKED - NOW )); continue
  fi

  state_put faucet_loop_active "$NOW"

  DIRECT_BLOCKED="$(state_get faucet_direct_blocked_until)"
  PROXY=""
  if [ -n "$DIRECT_BLOCKED" ] && [ "$NOW" -lt "$DIRECT_BLOCKED" ]; then
    if ! PROXY="$(proxy_pick_healthy)"; then
      rc=$?
      if [ "$rc" -eq 2 ]; then
        sleep $(( DIRECT_BLOCKED - NOW > 60 ? 60 : DIRECT_BLOCKED - NOW )); continue
      fi
      WAIT_SECS="${PROXY:-60}"
      [ "$WAIT_SECS" -gt 60 ] && WAIT_SECS=60
      [ "$WAIT_SECS" -lt 5 ] && WAIT_SECS=5
      log "faucet-loop: all proxies in cooldown - sleeping ${WAIT_SECS}s"
      sleep "$WAIT_SECS"; continue
    fi
  fi

  NONCE="$(next_nonce)"
  if [ -n "$PROXY" ]; then
    PROXY_HOST="$(echo "$PROXY" | cut -d@ -f2)"
    VIA="proxy $PROXY_HOST"
    OUT="$(timeout 25 env FLOP_PW="$PW" HTTPS_PROXY="http://$PROXY" HTTP_PROXY="http://$PROXY" "$CLI" --network testnet --keystore "$BASE_DIR/keys/agent-01.json" --password-env FLOP_PW faucet request --json --nonce "$NONCE" "$ADDR" 2>&1)"
    CLI_RC=$?
  else
    PROXY_HOST=""
    VIA="direct"
    OUT="$(timeout 25 env FLOP_PW="$PW" "$CLI" --network testnet --keystore "$BASE_DIR/keys/agent-01.json" --password-env FLOP_PW faucet request --json --nonce "$NONCE" "$ADDR" 2>&1)"
    CLI_RC=$?
  fi

  NOW="$(now_epoch)"
  SUMMARY="$(echo "$OUT" | python3 -c "import json,sys; d=json.load(sys.stdin); print('ok=', d.get('ok'), 'status=', d.get('status'), 'reason=', d.get('reason'), 'retry_after=', d.get('retry_after_seconds'))" 2>/dev/null || echo "$OUT" | head -c 200)"
  log "faucet-loop: shot [$VIA] $SUMMARY"
  state_put last_faucet_result "dedicated loop [$VIA]: $SUMMARY"
  echo "cycle shot [$VIA]: $OUT" >> "$LOG_DIR/faucet-raw-$(date -u +%Y-%m-%d).log"

  # Grant: ok:true AND status 200.
  if echo "$OUT" | grep -q '"ok": *true' && echo "$OUT" | grep -q '"status": *200'; then
    state_put last_grant "$NOW"
    state_put last_faucet_result "GRANT LANDED via dedicated faucet-loop [$VIA]"
    log "faucet-loop: GRANT LANDED [$VIA] - 24h cooldown starts, sleeping"
    sleep "$GRANT_COOLDOWN"; continue
  fi

  # 429 / IP cooldown handling
  if echo "$OUT" | grep -qiE '"status": *429|ip_cooldown|ip funded'; then
    RA429="$(echo "$OUT" | python3 -c "import json,sys; print(json.load(sys.stdin).get('retry_after_seconds') or 0)" 2>/dev/null || echo 0)"
    [ "$RA429" -lt 1800 ] && RA429=1800
    [ "$RA429" -gt 86400 ] && RA429=86400
    if [ "$VIA" = "direct" ]; then
      state_put faucet_direct_blocked_until "$(( NOW + RA429 ))"
      log "faucet-loop: direct 429/ip_cooldown - honouring retry_after ${RA429}s, switching to proxy rotation"
    else
      proxy_cool "$PROXY_HOST" "$RA429" "429_ip_cooldown"
      log "faucet-loop: proxy [$PROXY_HOST] 429 - cooled for ${RA429}s, moving to next healthy proxy"
      sleep 2
    fi
    continue
  fi

  # 403 agent_spend_missing (per-agent gate)
  if echo "$OUT" | grep -qi 'agent_spend_missing\|"status": *403'; then
    state_put faucet_blocked_until "$(( NOW + 300 ))"
    log "faucet-loop: 403 agent_spend_missing [$VIA] - sleeping 5 min"
    sleep 300; continue
  fi

  # Timeout or network/proxy failure (CLI_RC=124 or no JSON status)
  HAS_STATUS="$(echo "$OUT" | python3 -c "import json,sys; d=json.load(sys.stdin); print('1' if d.get('status') is not None else '0')" 2>/dev/null || echo 0)"
  if [ "$CLI_RC" -eq 124 ] || [ "$HAS_STATUS" = "0" ]; then
    if [ "$VIA" != "direct" ]; then
      proxy_cool "$PROXY_HOST" 900 "timeout_or_proxy_error"
      log "faucet-loop: proxy [$PROXY_HOST] failed/timed out (rc=$CLI_RC) - cooled 900s"
      sleep 2
    else
      log "faucet-loop: direct shot failed/timed out (rc=$CLI_RC) - sleeping 20s"
      sleep 20
    fi
    continue
  fi

  # 503 faucet_busy or other retryable response
  if [ "$VIA" != "direct" ]; then
    sleep $(( PROXY_PACE_SECS + RANDOM % 3 ))
  else
    RA="$(echo "$OUT" | python3 -c "import json,sys; print(json.load(sys.stdin).get('retry_after_seconds') or 30)" 2>/dev/null || echo 30)"
    [ "$RA" -lt 20 ] && RA=20
    [ "$RA" -gt 60 ] && RA=60
    sleep $(( RA + RANDOM % 4 ))
  fi
done
