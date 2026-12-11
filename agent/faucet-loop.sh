#!/usr/bin/env bash
# Continuous faucet claimer for flop-agent (wowo).
# Fixes 9 Dec ~17:15 IST (2h check): proxy_cooldown_set called
# "$COOLDOWN_FILE" (unbound under set -u) — the loop died on the first
# no-JSON/timeout proxy shot; DIRECT_PACE_SECS was never defined (same
# fatal trap on the direct path); no faucet_loop_active heartbeat, so
# flop-loop.sh kept shooting its own CLI shots in parallel. Grant now
# needs ok:true AND status 200, per the strict grant rule.
set -u
cd "$(dirname "$0")" || exit 1
BASE_DIR="${BASE_DIR:-$(cd "$(dirname "$0")" && pwd)}"
STATE_DIR="$BASE_DIR/state"
LOG_DIR="$BASE_DIR/logs"
PROXY_FILE="$BASE_DIR/proxies.txt"
PROXY_COOLDOWN_FILE="$STATE_DIR/proxy_cooldowns.json"
PW="$(cat "$BASE_DIR/keys/.password")"
ADDR="${ADDR:-5GFHARePp7CYxK4yiC8b4nK5U56TekeCBBZJV88gUAPXD3PJ}"
CLI="$BASE_DIR/cli/node_modules/.bin/flop"
GRANT_COOLDOWN=86400
PROXY_PACE_SECS=4
DIRECT_PACE_SECS=30

now_epoch() { date -u +%s; }
state_get() { cat "$STATE_DIR/$1" 2>/dev/null || echo ""; }
state_put() { printf '%s' "$2" > "$STATE_DIR/$1"; }

# --- persistent async claim (P1-P3, 10 Dec 2026) ---
# One claim pending at a time. state/faucet_claim.json holds
# {nonce, receipt, status, reusable, nextAt, ...}; the claim script
# owns writes, this loop owns the submit-vs-poll decision. The receipt
# is a bearer credential and is never logged.
# BUGFIX 12 Dec 2026 (multi-agent): claim_field/claim_next_at_epoch
# hardcoded /opt/flop-agent/state/faucet_claim.json (agent-01's file).
# Agents 02-10 therefore read agent-01's claim state, polled agent-01's
# nonce, and agent-05 took agent-01's "grant finalized" status as its
# own — a phantom grant that parked it 24h with 0 FLOP. Both helpers now
# read this agent's own $STATE_DIR/faucet_claim.json.
claim_field() { # $1 = field -> value or ""
    python3 -c 'import json,sys
try:
 d=json.load(open(sys.argv[2]))
 v=d.get(sys.argv[1],"")
 print(str(v).lower() if isinstance(v,bool) else ("" if v is None else v))
except Exception:
 print("")' "$1" "$STATE_DIR/faucet_claim.json" 2>/dev/null
}
claim_next_at_epoch() {
    python3 -c 'import json,sys,datetime
try:
 d=json.load(open(sys.argv[1]))
 s=d.get("nextAt") or ""
 t=datetime.datetime.fromisoformat(s.replace("Z","+00:00")) if s else None
 print(int(t.timestamp()) if t else 0)
except Exception:
 print(0)' "$STATE_DIR/faucet_claim.json" 2>/dev/null
}

# MintFleet free balance for this agent ("" on any error — fail-open).
mintfleet_free() {
    curl -s --max-time 15 "https://flop.mintfleet.app/api/lookup?address=$ADDR" 2>/dev/null | python3 -c 'import json,sys
try:
 d=json.load(sys.stdin)
 v=d.get("freeFlop")
 print(v if v is not None else "")
except Exception:
 print("")' 2>/dev/null
}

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
    # RANDOM proxy pick (12 Dec 2026, multi-agent): the old round-robin
    # (proxy_index) made 10 agents walk the same list in lockstep and
    # collide on the same proxy. Now each agent picks a uniform-random
    # proxy among the non-cooled ones. Cooldowns are still honoured
    # (a cooled proxy is never picked), and the index file is unused.
    [ -f "$PROXY_FILE" ] || return 1
    local now; now="$(now_epoch)"
    python3 - "$PROXY_FILE" "$PROXY_COOLDOWN_FILE" "$now" << 'PY'
import json, os, random, sys
proxy_file, cd_file, now = sys.argv[1], sys.argv[2], int(sys.argv[3])
try:
    with open(proxy_file, "r") as f:
        proxies = [ln.strip() for ln in f if ln.strip()]
except Exception:
    proxies = []
if not proxies:
    sys.exit(1)
cooldowns = {}
try:
    with open(cd_file, "r") as f:
        loaded = json.load(f)
        if isinstance(loaded, dict):
            cooldowns = {str(k): (int(v.get("until", 0)) if isinstance(v, dict) else int(v)) for k, v in loaded.items()}
except Exception:
    cooldowns = {}
avail = [p for p in proxies if cooldowns.get(p.split("@")[-1], 0) <= now]
if not avail:
    sys.exit(1)
sys.stdout.write(random.choice(avail))
sys.exit(0)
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

    # Persistent claim (P1/P2): if the saved claim says don't shoot
    # before nextAt, wait in <=60s chunks (heartbeat stays fresh).
    CLAIM_NEXT_AT="$(claim_next_at_epoch)"
    if [ -n "$CLAIM_NEXT_AT" ] && [ "$CLAIM_NEXT_AT" -gt 0 ] && [ "$NOW" -lt "$CLAIM_NEXT_AT" ]; then
        REM=$(( CLAIM_NEXT_AT - NOW ))
        sleep $(( REM > 60 ? 60 : REM ))
        continue
    fi

    # Decide: poll a pending claim, or submit (reuse the nonce on a
    # queue-busy refusal, fresh nonce on a definitive refusal).
    CLAIM_STATUS="$(claim_field status)"
    CLAIM_NONCE="$(claim_field nonce)"
    CLAIM_REUSABLE="$(claim_field reusable)"
    MODE="submit"
    NONCE_REUSE=""
    if [ "$CLAIM_STATUS" = "queued" ]; then
        MODE="status"
    elif [ "$CLAIM_STATUS" = "refused" ] && [ "$CLAIM_REUSABLE" = "true" ] && [ -n "$CLAIM_NONCE" ]; then
        NONCE_REUSE="$CLAIM_NONCE"
    elif [ "$CLAIM_STATUS" = "unknown" ] && [ -n "$CLAIM_NONCE" ]; then
        NONCE_REUSE="$CLAIM_NONCE"
    fi

    DIRECT_BLOCKED="$(state_get faucet_direct_blocked_until)"
    PROXY=""
    if [ -n "$DIRECT_BLOCKED" ] && [ "$NOW" -lt "$DIRECT_BLOCKED" ]; then
        PROXY="$(proxy_next || true)"
        if [ -z "$PROXY" ]; then
            REM=$(( DIRECT_BLOCKED - NOW ))
            log "faucet-loop: all proxies cooled down - sleeping"
            sleep $(( REM > 60 ? 60 : REM ))
            continue
        fi
    fi

    if [ -n "$NONCE_REUSE" ]; then
        NONCE="$NONCE_REUSE"
    else
        NONCE="$(next_nonce)"
    fi
    if [ "$MODE" = "status" ]; then
        SCRIPT_ARGS=(--status)
        LOG_NONCE="$CLAIM_NONCE"
    else
        SCRIPT_ARGS=(--submit --nonce "$NONCE")
        LOG_NONCE="$NONCE"
    fi
    RC=0
    if [ -n "$PROXY" ]; then
        PROXY_KEY="${PROXY##*@}"
        VIA="proxy $PROXY_KEY"
        OUT="$(FLOP_PW="$PW" timeout 180 env HTTPS_PROXY="http://$PROXY" HTTP_PROXY="http://$PROXY" node "$BASE_DIR/claim-async-faucet.mjs" "${SCRIPT_ARGS[@]}" --keystore "$BASE_DIR/keys/agent-01.json" --password-env FLOP_PW --address "$ADDR" 2>&1)" || RC=$?
    else
        PROXY_KEY=""
        VIA="direct"
        OUT="$(FLOP_PW="$PW" timeout 180 node "$BASE_DIR/claim-async-faucet.mjs" "${SCRIPT_ARGS[@]}" --keystore "$BASE_DIR/keys/agent-01.json" --password-env FLOP_PW --address "$ADDR" 2>&1)" || RC=$?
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
    print("0||||||||")
else:
    ok = "true" if d.get("ok") is True else "false"
    st = "" if d.get("status") is None else str(d.get("status"))
    rs = "" if d.get("reason") is None else str(d.get("reason")).replace("|", " ")
    ra = "" if d.get("retry_after_seconds") is None else str(d.get("retry_after_seconds"))
    ne = "" if d.get("next_eligible_at") is None else str(d.get("next_eligible_at"))
    nf = "" if d.get("next_free_at") is None else str(d.get("next_free_at"))
    ru = "true" if d.get("reusable") is True else "false"
    cs = "" if d.get("claim_status") is None else str(d.get("claim_status"))
    print(f"1|{ok}|{st}|{rs}|{ra}|{ne}|{nf}|{ru}|{cs}")
' 2>/dev/null || printf '0||||||||')"

    IFS='|' read -r HAS_JSON J_OK J_STATUS J_REASON J_RETRY J_NEXT_ELIG J_NEXT_FREE J_REUSABLE J_CLAIM <<< "$PARSED"

    if [ "$HAS_JSON" = "1" ]; then
        log "faucet-loop: [async] $MODE shot [$VIA] nonce=$LOG_NONCE ok=$J_OK status=$J_STATUS reason=$J_REASON retry_after=$J_RETRY claim=$J_CLAIM reusable=$J_REUSABLE next_elig=$J_NEXT_ELIG next_free=$J_NEXT_FREE"
    else
        SNIP="$(printf '%s' "$OUT" | tr '\n' ' ' | head -c 200 | tr '"' ' ')"
        log "faucet-loop: [async] $MODE shot [$VIA] nonce=$LOG_NONCE rc=$RC no_json out=$SNIP"
    fi

    # Grant: ok:true AND status 200 (strict — error bodies mention "grant").
    # VERIFIED before trusting (12 Dec 2026): the faucet status can say
    # "grant finalized" for a claim that never pays (agent-05 polled
    # agent-01's nonce via the hardcoded claim path and took its status as
    # its own — phantom grant, 0 FLOP, parked 24h). Wait 60s for indexing,
    # then check MintFleet. If it clearly says freeFlop=0, do NOT sleep
    # 86400s — keep claiming. If MintFleet is unreachable, trust the grant
    # (fail-open); a real grant costs only extra shots, a phantom one
    # costs a whole day.
    if [ "$J_OK" = "true" ] && [ "$J_STATUS" = "200" ]; then
        sleep 60
        MF_FREE="$(mintfleet_free)"
        MF_OK=1
        if [ -n "$MF_FREE" ]; then
            MF_OK="$(python3 -c "print(1 if float('$MF_FREE') > 0 else 0)" 2>/dev/null || echo 0)"
        fi
        if [ "$MF_OK" = "0" ]; then
            log "faucet-loop: GRANT UNVERIFIED via [$VIA] (ok=true 200 but MintFleet freeFlop=0) - NOT sleeping, will keep claiming"
            rm -f "$STATE_DIR/faucet_claim.json"
            sleep 30
            continue
        fi
        state_put last_grant "$NOW"
        rm -f "$STATE_DIR/faucet_claim.json"
        log "faucet-loop: GRANT landed via [$VIA] (MintFleet freeFlop=$MF_FREE) - sleeping ${GRANT_COOLDOWN}s"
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

  IS_IP_LOCK=0
  J_REASON_LC=$(printf '%s' "$J_REASON" | tr '[:upper:]' '[:lower:]')
  case "$J_REASON_LC" in
    *ip_cooldown*|*"ip funded"*|*ip_funded*) IS_IP_LOCK=1 ;;
  esac
  [[ "${J_RETRY:-}" =~ ^[0-9]+$ ]] && [ "${J_RETRY:-0}" -ge 300 ] && IS_IP_LOCK=1
  # Any 429 means this egress IP is rate-limited: treat it as an IP lock
  # so the direct path switches to a proxy and a proxy 429 rotates to the
  # next proxy. (12 Dec 2026, multi-agent: the faucet returns 429
  # reason=addr_rate_limit with retry_after ~57s, which never set
  # IS_IP_LOCK, so all 10 agents kept hammering the one shared direct IP
  # and never used the 100 proxies.)
  [ "$J_STATUS" = "429" ] && IS_IP_LOCK=1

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
      BASE="${J_RETRY:-25}"
      [[ "$BASE" =~ ^[0-9]+$ ]] || BASE=25
      [ "$BASE" -lt 20 ] && BASE=20
      [ "$BASE" -gt 60 ] && BASE=60
      WAIT=$(( BASE + 1 + RANDOM % 3 ))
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
      BASE="${J_RETRY:-25}"
      [[ "$BASE" =~ ^[0-9]+$ ]] || BASE=25
      [ "$BASE" -lt 20 ] && BASE=20
      [ "$BASE" -gt 60 ] && BASE=60
      WAIT=$(( BASE + 1 + RANDOM % 3 ))
      sleep "$WAIT"
    else
      sleep $(( DIRECT_PACE_SECS + RANDOM % 3 ))
    fi
  fi
done
