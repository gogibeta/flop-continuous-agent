#!/usr/bin/env bash
# Dedicated faucet shooter - distinguishes per-IP 429 vs per-address 429.
#
# Updates (9 Dec 2026):
# - Distinguishes per-IP cooldown 429 (reason=ip_cooldown or retry_after>=300)
#   from per-address rate-limit 429 (reason="" and retry_after<300).
#   * Per-IP 429: cools THAT proxy in state/proxy_cooldowns.json for retry_after
#     (clamped 1800..86400s) and rotates immediately to the next healthy proxy.
#   * Per-address 429: does NOT cool the proxy; sleeps retry_after + 2s so the
#     address window reopens cleanly without wasting shots.
# - On 503 faucet_busy: honours retry_after_seconds (clamped 20..60s) + 1..3s
#   jitter so every shot lands right when the per-address window is open.
# - Wraps CLI calls in `timeout 25` so dead/hanging proxies are cooled for 900s.
# - Passes monotonic millisecond --nonce (state/last_faucet_nonce).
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
import json, sys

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

clean = {}
for k, v in cd.items():
    until = int(v.get('until', 0)) if isinstance(v, dict) else (int(v) if isinstance(v, (int, float)) else 0)
    reason = v.get('reason', 'cooldown') if isinstance(v, dict) else 'cooldown'
    if until > now_s:
        clean[k] = {"until": until, "reason": reason}
try:
    with open(cd_file, 'w', encoding='utf-8') as f:
        json.dump(clean, f)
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
    entry = clean.get(host)
    if entry and int(entry['until']) > now_s:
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
clean = {}
for k, v in cd.items():
    u = int(v.get('until', 0)) if isinstance(v, dict) else (int(v) if isinstance(v, (int, float)) else 0)
    r = v.get('reason', 'cooldown') if isinstance(v, dict) else 'cooldown'
    if u > now_s:
        clean[k] = {"until": u, "reason": r}
clean[host] = {"until": until, "reason": reason}
with open(cd_file, 'w', encoding='utf-8') as f:
    json.dump(clean, f)
PY
}

log "faucet-loop: started - smart 429 split (ip_cooldown vs addr_rate) + retry_after pacing"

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
  CLI_RC=0
  if [ -n "$PROXY" ]; then
    PROXY_HOST="$(echo "$PROXY" | cut -d@ -f2)"
    VIA="proxy $PROXY_HOST"
    OUT="$(timeout 25 env FLOP_PW="$PW" HTTPS_PROXY="http://$PROXY" HTTP_PROXY="http://$PROXY" "$CLI" --network testnet --keystore "$BASE_DIR/keys/agent-01.json" --password-env FLOP_PW faucet request --json --nonce "$NONCE" "$ADDR" 2>&1)" || CLI_RC=$?
  else
    PROXY_HOST=""
    VIA="direct"
    OUT="$(timeout 25 env FLOP_PW="$PW" "$CLI" --network testnet --keystore "$BASE_DIR/keys/agent-01.json" --password-env FLOP_PW faucet request --json --nonce "$NONCE" "$ADDR" 2>&1)" || CLI_RC=$?
  fi

  NOW="$(now_epoch)"
  # Parse JSON fields safely in one python call
  PARSED="$(echo "$OUT" | python3 -c '
import json, sys
raw = sys.stdin.read()
try:
    idx = raw.find("{")
    d = json.loads(raw[idx:] if idx >= 0 else raw)
    ok = str(bool(d.get("ok"))).lower()
    st = "" if d.get("status") is None else str(d.get("status"))
    rs = "" if d.get("reason") is None else str(d.get("reason"))
    ra = "0" if d.get("retry_after_seconds") is None else str(int(d.get("retry_after_seconds")))
    msg = str(d.get("message") or "").replace("\n", " ")[:180]
    print(f"1\t{ok}\t{st}\t{rs}\t{ra}\t{msg}")
except Exception:
    print("0\tfalse\t\t\t0\t" + raw.replace("\n", " ")[:180])
' 2>/dev/null || echo -e "0\tfalse\t\t\t0\tparse_err")"

  IFS=$'\t' read -r HAS_JSON J_OK J_STATUS J_REASON J_RA J_MSG <<< "$PARSED"
  SUMMARY="nonce=$NONCE ok=$J_OK status=$J_STATUS reason=$J_REASON retry_after=$J_RA"
  log "faucet-loop: shot [$VIA] $SUMMARY"
  state_put last_faucet_result "dedicated loop [$VIA]: $SUMMARY"
  echo "cycle shot [$VIA]: $OUT" >> "$LOG_DIR/faucet-raw-$(date -u +%Y-%m-%d).log"

  # 1. Grant landed!
  if [ "$J_OK" = "true" ] && [ "$J_STATUS" = "200" ]; then
    state_put last_grant "$NOW"
    state_put last_faucet_result "GRANT LANDED via dedicated faucet-loop [$VIA]"
    log "faucet-loop: GRANT LANDED [$VIA] - 24h cooldown starts, sleeping"
    sleep "$GRANT_COOLDOWN"; continue
  fi

  # 2. HTTP 429: split IP cooldown (long) vs per-address rate limit (short)
  if [ "$J_STATUS" = "429" ] || echo "$J_REASON $J_MSG" | grep -qiE 'ip_cooldown|ip funded'; then
    RA_NUM="${J_RA:-0}"
    [[ "$RA_NUM" =~ ^[0-9]+$ ]] || RA_NUM=0
    IS_IP_LOCK=0
    if echo "$J_REASON $J_MSG" | grep -qiE 'ip_cooldown|ip funded'; then
      IS_IP_LOCK=1
    elif [ "$RA_NUM" -ge 300 ]; then
      IS_IP_LOCK=1
    fi

    if [ "$IS_IP_LOCK" -eq 1 ]; then
      LOCK_S="$RA_NUM"
      [ "$LOCK_S" -lt 1800 ] && LOCK_S=1800
      [ "$LOCK_S" -gt 86400 ] && LOCK_S=86400
      if [ "$VIA" = "direct" ]; then
        state_put faucet_direct_blocked_until "$(( NOW + LOCK_S ))"
        log "faucet-loop: direct 429 ip_cooldown - honouring ${LOCK_S}s, switching to proxy rotation"
      else
        proxy_cool "$PROXY_HOST" "$LOCK_S" "429_ip_cooldown"
        log "faucet-loop: proxy [$PROXY_HOST] 429 ip_cooldown - cooled ${LOCK_S}s, rotating immediately"
        sleep 2
      fi
    else
      # Short per-address 429: do NOT cool proxy; honour retry_after + 2s
      WAIT_S=$(( RA_NUM + 2 ))
      [ "$WAIT_S" -lt 15 ] && WAIT_S=15
      [ "$WAIT_S" -gt 120 ] && WAIT_S=120
      log "faucet-loop: per-address 429 rate-limit [$VIA] (retry_after=${RA_NUM}s) - sleeping ${WAIT_S}s without cooling proxy"
      sleep "$WAIT_S"
    fi
    continue
  fi

  # 3. 403 agent_spend_missing (per-agent gate)
  if [ "$J_STATUS" = "403" ] || echo "$J_REASON $J_MSG" | grep -qi 'agent_spend_missing'; then
    state_put faucet_blocked_until "$(( NOW + 300 ))"
    log "faucet-loop: 403 agent_spend_missing [$VIA] - sleeping 5 min"
    sleep 300; continue
  fi

  # 4. Timeout or proxy/network failure (no HTTP status returned)
  if [ "$CLI_RC" -eq 124 ] || [ "$HAS_JSON" = "0" ] || [ -z "$J_STATUS" ]; then
    if [ "$VIA" != "direct" ]; then
      proxy_cool "$PROXY_HOST" 900 "timeout_or_proxy_error"
      log "faucet-loop: proxy [$PROXY_HOST] timeout/error (rc=$CLI_RC) - cooled 900s"
      sleep 2
    else
      log "faucet-loop: direct shot timeout/error (rc=$CLI_RC) - sleeping 20s"
      sleep 20
    fi
    continue
  fi

  # 5. 503 faucet_busy or other retryable status: honour retry_after_seconds + 1..3s jitter
  RA_S="${J_RA:-30}"
  [[ "$RA_S" =~ ^[0-9]+$ ]] || RA_S=30
  [ "$RA_S" -lt 20 ] && RA_S=20
  [ "$RA_S" -gt 60 ] && RA_S=60
  sleep $(( RA_S + 1 + RANDOM % 3 ))
done
