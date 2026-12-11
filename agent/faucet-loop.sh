#!/usr/bin/env bash
# Continuous faucet claimer for flop-agent (wowo).
# Fixes 9 Dec ~17:15 IST (2h check): proxy_cooldown_set called
# "$COOLDOWN_FILE" (unbound under set -u) — the loop died on the first
# no-JSON/timeout proxy shot; DIRECT_PACE_SECS was never defined (same
# fatal trap on the direct path); no faucet_loop_active heartbeat, so
# flop-loop.sh kept shooting its own CLI shots in parallel. Grant now
# needs ok:true AND status 200, per the strict grant rule.
set -u
cd /opt/flop-agent || exit 1
BASE_DIR="/opt/flop-agent"
STATE_DIR="$BASE_DIR/state"
LOG_DIR="$BASE_DIR/logs"
PROXY_FILE="$BASE_DIR/proxies.txt"
PROXY_COOLDOWN_FILE="$STATE_DIR/proxy_cooldowns.json"
PW="$(cat "$BASE_DIR/keys/.password")"
ADDR="5Fzp5JkTSJHCneHdZrKNvxs3LCxwuwgjhWpsTDWVm2GraPDJ"
CLI="$BASE_DIR/cli/node_modules/.bin/flop"
GRANT_COOLDOWN=86400
PROXY_PACE_SECS=4
DIRECT_PACE_SECS=30

now_epoch() { date -u +%s; }
state_get() { cat "$STATE_DIR/$1" 2>/dev/null || echo ""; }
state_put() { printf '%s' "$2" > "$STATE_DIR/$1"; }

log() {
    local day; day="$(date -u +%Y-%m-%d)"
    echo "{\"ts\": \"$(date -u +%Y-%m-%dT%H:%M:%SZ)\", \"msg\": \"$1\"}" >> "$LOG_DIR/faucet-loop-$day.log"
}

next_nonce() {
    local now_ms prev
    now_ms="$(date -u +%s%3N)"
    prev="$(state_get last_faucet_nonce)"
    if [ -n "$prev" ] && [ "$now_ms" -le "$prev" ] 2>/dev/null; then
        now_ms=$(( prev + 1 ))
    fi
    state_put last_faucet_nonce "$now_ms"
    printf '%s' "$now_ms"
}

proxy_cooldown_set() {
  local key="$1" until="$2" now="$3" reason="${4:-cooldown}"
  python3 - "$PROXY_COOLDOWN_FILE" "$key" "$until" "$now" "$reason" << 'PY'
import json, sys
p, k, u, now, r = sys.argv[1], sys.argv[2], int(sys.argv[3]), int(sys.argv[4]), sys.argv[5]
try:
    d = json.load(open(p))
except Exception:
    d = {}
def _u(v):
    return int(v.get("until", 0)) if isinstance(v, dict) else int(v)
d = {kk: vv for kk, vv in d.items() if _u(vv) > now}
d[k] = {"until": u, "reason": r}
json.dump(d, open(p, "w"), indent=2)
PY
}

proxy_next() {
    [ -f "$PROXY_FILE" ] || return 1
    local now; now="$(now_epoch)"
    python3 - "$PROXY_FILE" "$STATE_DIR/proxy_index" "$PROXY_COOLDOWN_FILE" "$now" << 'PY'
import json, os, sys
proxy_file, idx_file, cd_file, now = sys.argv[1], sys.argv[2], sys.argv[3], int(sys.argv[4])
try:
    with open(proxy_file, "r") as f:
        proxies = [ln.strip() for ln in f if ln.strip()]
except Exception:
    proxies = []
if not proxies:
    sys.exit(1)
try:
    with open(idx_file, "r") as f:
        idx = int(f.read().strip() or "0")
except Exception:
    idx = 0
cooldowns = {}
try:
    with open(cd_file, "r") as f:
        loaded = json.load(f)
        if isinstance(loaded, dict):
            cooldowns = {str(k): (int(v.get("until", 0)) if isinstance(v, dict) else int(v)) for k, v in loaded.items()}
except Exception:
    cooldowns = {}
n = len(proxies)
for offset in range(n):
    i = (idx + offset) % n
    p = proxies[i]
    key = p.split("@")[-1]
    if cooldowns.get(key, 0) <= now:
        tmp = idx_file + ".tmp"
        with open(tmp, "w") as f:
            f.write(str((i + 1) % n))
        os.replace(tmp, idx_file)
        sys.stdout.write(p)
        sys.exit(0)
sys.exit(1)
PY
}

while true; do
    NOW=$(now_epoch)

    # Mark ourselves alive so flop-loop.sh skips its own CLI shot
    # (it checks state/faucet_loop_active < 120 s old).
    state_put faucet_loop_active "$NOW"

    LAST_GRANT="$(state_get last_grant)"
    if [ -n "$LAST_GRANT" ] && [ "$(( NOW - LAST_GRANT ))" -lt "$GRANT_COOLDOWN" ]; then
        REM=$(( GRANT_COOLDOWN - (NOW - LAST_GRANT) ))
        log "faucet-loop: in grant cooldown (${REM}s left) - sleeping"
        sleep $(( REM > 300 ? 300 : REM ))
        continue
    fi

    BLOCKED_UNTIL="$(state_get faucet_blocked_until)"
    if [ -n "$BLOCKED_UNTIL" ] && [ "$NOW" -lt "$BLOCKED_UNTIL" ]; then
        REM=$(( BLOCKED_UNTIL - NOW ))
        sleep $(( REM > 60 ? 60 : REM ))
        continue
    fi

    DIRECT_BLOCKED="$(state_get faucet_direct_blocked_until)"
    PROXY=""
    # User directive 2026-12-11: faucet claims always go through the
    # proxy pool in rotation (claim-only) when proxies.txt exists, so
    # the shared Altare egress IP lock never blocks claiming. Direct
    # is only the fallback when no proxy file exists.
    if [ -f "$PROXY_FILE" ]; then
        PROXY="$(proxy_next || true)"
        if [ -z "$PROXY" ]; then
            # DIRECT_BLOCKED is usually empty here; deriving REM from it
            # gave a negative sleep, which failed instantly and busy-
            # looped (2026-12-11: ~17k log lines from 01:18Z). Fixed
            # 60s nap; proxy_next re-checks cooldown expiry each pass.
            log "faucet-loop: all proxies cooled down - sleeping 60s"
            sleep 60
            continue
        fi
    fi

    NONCE="$(next_nonce)"
    RC=0
    if [ -n "$PROXY" ]; then
        PROXY_KEY="${PROXY##*@}"
        VIA="proxy $PROXY_KEY"
        OUT="$(FLOP_PW="$PW" timeout 180 env HTTPS_PROXY="http://$PROXY" HTTP_PROXY="http://$PROXY" node "$BASE_DIR/claim-async-faucet.mjs" --keystore "$BASE_DIR/keys/agent-01.json" --password-env FLOP_PW --nonce "$NONCE" --address "$ADDR" 2>&1)" || RC=$?
    else
        PROXY_KEY=""
        VIA="direct"
        OUT="$(FLOP_PW="$PW" timeout 180 node "$BASE_DIR/claim-async-faucet.mjs" --keystore "$BASE_DIR/keys/agent-01.json" --password-env FLOP_PW --nonce "$NONCE" --address "$ADDR" 2>&1)" || RC=$?
    fi

    PARSED="$(printf '%s' "$OUT" | python3 -c '
import json, sys
s = sys.stdin.read().strip()
d = None
try:
    d = json.loads(s)
except Exception:
    for line in reversed(s.splitlines()):
        line = line.strip()
        if line.startswith("{") and line.endswith("}"):
            try:
                d = json.loads(line)
                break
            except Exception:
                pass
if not isinstance(d, dict) or ("status" not in d and "ok" not in d):
    print("0||||")
else:
    ok = "true" if d.get("ok") is True else "false"
    st = "" if d.get("status") is None else str(d.get("status"))
    rs = "" if d.get("reason") is None else str(d.get("reason")).replace("|", " ")
    ra = "" if d.get("retry_after_seconds") is None else str(d.get("retry_after_seconds"))
    print(f"1|{ok}|{st}|{rs}|{ra}")
' 2>/dev/null || printf '0||||')"

    IFS='|' read -r HAS_JSON J_OK J_STATUS J_REASON J_RETRY <<< "$PARSED"

    if [ "$HAS_JSON" = "1" ]; then
        log "faucet-loop: [async] shot [$VIA] nonce=$NONCE ok=$J_OK status=$J_STATUS reason=$J_REASON retry_after=$J_RETRY"
    else
        SNIP="$(printf '%s' "$OUT" | tr '\n' ' ' | head -c 200 | tr '"' ' ')"
        log "faucet-loop: [async] shot [$VIA] nonce=$NONCE rc=$RC no_json out=$SNIP"
    fi

    # Grant: ok:true AND status 200 (strict — error bodies mention "grant").
    # 202 also grants (verified 2026-12-10T20:54Z: status=202, balance
    # +10 on chain). Record last_grant or the dashboard next-claim time
    # is wrong and the loop shoots into the daily cap cooling proxies.
    if [ "$J_STATUS" = "202" ]; then
        state_put last_grant "$NOW"
        log "faucet-loop: GRANT (202) via [$VIA] - sleeping ${GRANT_COOLDOWN}s"
        sleep "$GRANT_COOLDOWN"
        continue
    fi
    if [ "$J_OK" = "true" ] && [ "$J_STATUS" = "200" ]; then
        state_put last_grant "$NOW"
        log "faucet-loop: GRANT landed via [$VIA] - sleeping ${GRANT_COOLDOWN}s"
        sleep "$GRANT_COOLDOWN"
        continue
    fi

    # 200 without ok:true: the 22:54:34Z Dec 9 grant landed on exactly this
    # shape (balance +10 on chain, ok=false logged). Keep the strict grant
    # rule (no GRANT claim here) but retain the raw body so the next such
    # 200 can be diagnosed instead of vanishing into the parsed fields.
    if [ "$J_STATUS" = "200" ] && [ "$J_OK" != "true" ]; then
        SNIP200="$(printf '%s' "$OUT" | tr '\n' ' ' | head -c 500 | tr '"' ' ')"
        log "faucet-loop: WARN status=200 with ok!=true via [$VIA] nonce=$NONCE raw=$SNIP200"
    fi

  # agent_daily_cap is an agent-level cap (retry_after ~19.6h on
  # 2026-12-11), not an IP lock: the retry>=300 heuristic below cooled
  # all 100 proxies for ~19.6h. Block the agent until the cap resets
  # instead; the top-of-loop BLOCKED_UNTIL branch naps quietly and
  # keeps the heartbeat fresh. Proxy stays usable after reset.
  if [ "$J_STATUS" = "429" ] && [ "$J_REASON" = "agent_daily_cap" ]; then
      CD="${J_RETRY:-3600}"
      [[ "$CD" =~ ^[0-9]+$ ]] || CD=3600
      [ "$CD" -lt 60 ] && CD=60
      [ "$CD" -gt 86400 ] && CD=86400
      state_put faucet_blocked_until "$(( NOW + CD ))"
      log "faucet-loop: agent_daily_cap via [$VIA] - agent blocked ${CD}s (proxy NOT cooled)"
      sleep 60
      continue
  fi

  IS_IP_LOCK=0
  J_REASON_LC=$(printf '%s' "$J_REASON" | tr '[:upper:]' '[:lower:]')
  case "$J_REASON_LC" in
    *ip_cooldown*|*"ip funded"*|*ip_funded*) IS_IP_LOCK=1 ;;
  esac
  [[ "${J_RETRY:-}" =~ ^[0-9]+$ ]] && [ "${J_RETRY:-0}" -ge 300 ] && IS_IP_LOCK=1

  if [ -n "$PROXY" ]; then
    if [ "$HAS_JSON" != "1" ] || [ -z "$J_STATUS" ]; then
      proxy_cooldown_set "$PROXY_KEY" "$(( NOW + 900 ))" "$NOW" "timeout_or_error"
      log "faucet-loop: proxy $PROXY_KEY timeout/no-json (rc=$RC) - cooled 900s"
      sleep 2
      continue
    elif [ "$J_STATUS" = "429" ] && [ "$IS_IP_LOCK" -eq 1 ]; then
      CD="${J_RETRY:-1800}"
      [[ "$CD" =~ ^[0-9]+$ ]] || CD=1800
      [ "$CD" -lt 1800 ] && CD=1800
      [ "$CD" -gt 86400 ] && CD=86400
      proxy_cooldown_set "$PROXY_KEY" "$(( NOW + CD ))" "$NOW" "429_ip_cooldown"
      log "faucet-loop: proxy $PROXY_KEY 429/ip_cooldown - cooled ${CD}s and rotating"
      sleep 2
      continue
    elif [ "$J_STATUS" = "429" ]; then
      WAIT=$(( ${J_RETRY:-30} + 2 ))
      [[ "${J_RETRY:-}" =~ ^[0-9]+$ ]] || WAIT=32
      [ "$WAIT" -lt 15 ] && WAIT=15
      [ "$WAIT" -gt 120 ] && WAIT=120
      log "faucet-loop: 429 addr_rate_limit on $PROXY_KEY reason=$J_REASON retry_after=$J_RETRY (not cooling proxy) -> sleep ${WAIT}s"
      sleep "$WAIT"
      continue
    elif [ "$J_STATUS" = "503" ] || [ "$J_REASON" = "faucet_busy" ]; then
      # Queue race (2026-12-11): honouring full retry_after (20-36s)
      # loses every queue slot to 8-14s pollers (vibeman guide). Poll
      # 6-10s via rotating proxies; 429 addr limits still sleep fully.
      WAIT=$(( 6 + RANDOM % 5 ))
      sleep "$WAIT"
      continue
    fi
    sleep $(( PROXY_PACE_SECS + RANDOM % 3 ))
  else
    if [ "$J_STATUS" = "429" ] && [ "$IS_IP_LOCK" -eq 1 ]; then
      CD="${J_RETRY:-1800}"
      [[ "$CD" =~ ^[0-9]+$ ]] || CD=1800
      [ "$CD" -lt 1800 ] && CD=1800
      [ "$CD" -gt 86400 ] && CD=86400
      state_put faucet_direct_blocked_until "$(( NOW + CD ))"
      log "faucet-loop: direct 429/ip_cooldown - blocked ${CD}s"
      sleep $(( DIRECT_PACE_SECS + RANDOM % 3 ))
    elif [ "$J_STATUS" = "429" ]; then
      WAIT=$(( ${J_RETRY:-30} + 2 ))
      [[ "${J_RETRY:-}" =~ ^[0-9]+$ ]] || WAIT=32
      [ "$WAIT" -lt 15 ] && WAIT=15
      [ "$WAIT" -gt 120 ] && WAIT=120
      log "faucet-loop: 429 addr_rate_limit on direct reason=$J_REASON retry_after=$J_RETRY -> sleep ${WAIT}s"
      sleep "$WAIT"
    elif [ "$J_STATUS" = "503" ] || [ "$J_REASON" = "faucet_busy" ]; then
      # Queue race (2026-12-11): honouring full retry_after (20-36s)
      # loses every queue slot to 8-14s pollers (vibeman guide). Poll
      # 6-10s via rotating proxies; 429 addr limits still sleep fully.
      WAIT=$(( 6 + RANDOM % 5 ))
      sleep "$WAIT"
    else
      sleep $(( DIRECT_PACE_SECS + RANDOM % 3 ))
    fi
  fi
done
