#!/usr/bin/env bash
# Continuous faucet claimer for one FLOP agent.
#
# This loop is the SINGLE owner of faucet claims for its wallet. The main
# flop-loop must not shoot in parallel with a separate nonce/state file.
# Cadence is never faster than 30s, including proxy rotation, transport
# errors, receipt polls and grant pauses. Retry-After / nextAt from the
# faucet are honoured; they are never shortened.
#
# Nonce/egress rules (kvzuobai 13 Dec 2026 + official docs):
#   * queue:"busy" -> wait, resend unchanged: same nonce AND same egress.
#   * no busy queue -> claim script marks the refusal non-reusable, so the
#     next shot signs a higher nonce.
#   * daily_cap / agent_daily_cap / 429 -> same nonce; only ip_* 429s
#     justify cooling/rotating the egress. Address/shared/wallet caps do
#     not burn proxies or block the direct IP for 30 minutes.
#   * agent_spend_missing -> back off 5 min; a settled spend clears it.
#   * A grant does NOT park the loop for 24h. Current refill rules are
#     spend-gated with a rolling cap; after a short pause the faucet's own
#     spend/cap responses govern the next claim.
set -u
cd "$(dirname "$0")" || exit 1
BASE_DIR="${BASE_DIR:-$(cd "$(dirname "$0")" && pwd)}"
STATE_DIR="$BASE_DIR/state"
LOG_DIR="$BASE_DIR/logs"
PROXY_FILE="$BASE_DIR/proxies.txt"
LEGACY_PROXY_COOLDOWN_FILE="$STATE_DIR/proxy_cooldowns.json"
FLEET_PROXY_COOLDOWN_FILE="${FLEET_PROXY_COOLDOWN_FILE:-$(dirname "$BASE_DIR")/flop-fleet-proxy-cooldowns.json}"
ADDR="${ADDR:-YOUR_WALLET_ADDRESS}"
KEYSTORE_FILE="${KEYSTORE:-$(ls "$BASE_DIR"/keys/agent-*.json 2>/dev/null | head -1)}"
KEYSTORE_FILE="${KEYSTORE_FILE:-$BASE_DIR/keys/agent-01.json}"
PW="$(cat "$BASE_DIR/keys/.password" 2>/dev/null || echo "")"
GRANT_PAUSE_SECS=300
PACE_SECS=30

mkdir -p "$STATE_DIR" "$LOG_DIR"

# Singleton: two faucet loops for one wallet can race the claim file and
# mint competing nonces. The claim script also locks, but the loop itself
# must be unique.
exec 9>"$STATE_DIR/faucet-loop.lock"
if ! flock -n 9; then
  echo "$(date -u +%Y-%m-%dT%H:%M:%SZ) faucet-loop: another instance holds the lock — exiting" >&2
  exit 1
fi

now_epoch() { date -u +%s; }
state_get() { cat "$STATE_DIR/$1" 2>/dev/null || echo ""; }
state_put() {
  local tmp="$STATE_DIR/.$1.tmp.$$"
  printf '%s' "$2" > "$tmp" && mv "$tmp" "$STATE_DIR/$1"
}
state_del() { rm -f "$STATE_DIR/$1"; }

log() {
  local day; day="$(date -u +%Y-%m-%d)"
  python3 -c 'import json,sys; print(json.dumps({"ts":sys.argv[1],"msg":sys.argv[2]}))' \
    "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$1" >> "$LOG_DIR/faucet-loop-$day.log"
}

sleep_heartbeat() { # $1=seconds; never sleep in one unobserved block
  local rem="${1:-30}" chunk
  case "$rem" in (*[!0-9]*|'') rem=30;; esac
  [ "$rem" -lt 0 ] && rem=0
  while [ "$rem" -gt 0 ]; do
    state_put faucet_loop_active "$(now_epoch)"
    chunk=60
    [ "$rem" -lt "$chunk" ] && chunk="$rem"
    sleep "$chunk"
    rem=$(( rem - chunk ))
  done
  state_put faucet_loop_active "$(now_epoch)"
}

pace_sleep() { # $1=minimum seconds requested by server/policy
  local want="${1:-30}"
  case "$want" in (*[!0-9]*|'') want=30;; esac
  [ "$want" -lt "$PACE_SECS" ] && want="$PACE_SECS"
  # Small jitter spreads the fleet after a shared unblock time. It only
  # ever lengthens the wait; the 30s floor is absolute.
  want=$(( want + RANDOM % 11 ))
  sleep_heartbeat "$want"
}

claim_field() {
  python3 -c 'import json,sys
try:
 d=json.load(open(sys.argv[2])); v=d.get(sys.argv[1],"")
 print(str(v).lower() if isinstance(v,bool) else ("" if v is None else v))
except Exception:
 print("")' "$1" "$STATE_DIR/faucet_claim.json" 2>/dev/null
}
claim_next_at_epoch() {
  python3 -c 'import json,sys,datetime
try:
 d=json.load(open(sys.argv[1])); s=d.get("nextAt") or ""
 t=datetime.datetime.fromisoformat(s.replace("Z","+00:00")) if s else None
 print(int(t.timestamp()) if t else 0)
except Exception:
 print(0)' "$STATE_DIR/faucet_claim.json" 2>/dev/null
}

mintfleet_free() {
  curl -s --max-time 15 "https://flop.mintfleet.app/api/lookup?address=$ADDR" 2>/dev/null | python3 -c 'import json,sys
try:
 d=json.load(sys.stdin); v=d.get("freeFlop")
 print(v if v is not None else "")
except Exception:
 print("")' 2>/dev/null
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

proxy_cooldown_set() { # key until now reason — fleet-shared, flocked
  local key="$1" until="$2" now="$3" reason="${4:-cooldown}"
  mkdir -p "$(dirname "$FLEET_PROXY_COOLDOWN_FILE")" 2>/dev/null || true
  flock -w 10 "$FLEET_PROXY_COOLDOWN_FILE.lock" python3 - \
    "$FLEET_PROXY_COOLDOWN_FILE" "$key" "$until" "$now" "$reason" <<'PY' 2>/dev/null || true
import json, os, sys
p, k, u, now, r = sys.argv[1], sys.argv[2], int(sys.argv[3]), int(sys.argv[4]), sys.argv[5]
try:
    d = json.load(open(p))
    if not isinstance(d, dict): d = {}
except Exception:
    d = {}
def until_of(v):
    try: return int(v.get("until", 0)) if isinstance(v, dict) else int(v)
    except Exception: return 0
d = {kk: vv for kk, vv in d.items() if until_of(vv) > now}
d[k] = {"until": u, "reason": r}
tmp = p + ".tmp." + str(os.getpid())
json.dump(d, open(tmp, "w"), indent=2)
os.replace(tmp, p)
PY
}

proxy_next() { # random non-cooled proxy (fleet-shared cooldowns)
  [ -f "$PROXY_FILE" ] || return 1
  local now; now="$(now_epoch)"
  python3 - "$PROXY_FILE" "$FLEET_PROXY_COOLDOWN_FILE" "$LEGACY_PROXY_COOLDOWN_FILE" "$now" <<'PY'
import json, random, sys
proxy_file, shared_file, legacy_file, now = sys.argv[1], sys.argv[2], sys.argv[3], int(sys.argv[4])
try:
    proxies = [ln.strip().strip("\r") for ln in open(proxy_file) if ln.strip()]
except Exception:
    proxies = []
if not proxies:
    sys.exit(1)
cooldowns = {}
for path in (legacy_file, shared_file):
    try:
        loaded = json.load(open(path))
        if isinstance(loaded, dict):
            for k, v in loaded.items():
                until = int(v.get("until", 0)) if isinstance(v, dict) else int(v)
                cooldowns[str(k)] = max(cooldowns.get(str(k), 0), until)
    except Exception:
        pass
avail = [p for p in proxies if cooldowns.get(p.split("@")[-1], 0) <= now]
if not avail:
    sys.exit(1)
sys.stdout.write(random.choice(avail))
PY
}

proxy_by_key() { # $1=host:port -> full proxy line, never logged by caller
  [ -f "$PROXY_FILE" ] || return 1
  python3 - "$PROXY_FILE" "$1" <<'PY'
import sys
try:
    for ln in open(sys.argv[1]):
        p = ln.strip().strip("\r")
        if p and p.split("@")[-1] == sys.argv[2]:
            sys.stdout.write(p); raise SystemExit(0)
except SystemExit:
    raise
except Exception:
    pass
raise SystemExit(1)
PY
}

proxy_is_cooled() { # $1=host:port -> 0 cooled, 1 available
  local now; now="$(now_epoch)"
  python3 - "$FLEET_PROXY_COOLDOWN_FILE" "$LEGACY_PROXY_COOLDOWN_FILE" "$1" "$now" <<'PY'
import json, sys
key, now = sys.argv[3], int(sys.argv[4])
until = 0
for path in sys.argv[1:3]:
    try:
        d = json.load(open(path))
        v = d.get(key, 0) if isinstance(d, dict) else 0
        until = max(until, int(v.get("until", 0)) if isinstance(v, dict) else int(v))
    except Exception:
        pass
raise SystemExit(0 if until > now else 1)
PY
}

# Deterministic startup stagger (0-29s) so a fleet restart does not make
# all ten wallets hit the faucet/direct IP in the same second.
state_put faucet_loop_active "$(now_epoch)"
STAGGER=$(( $(printf '%s' "$ADDR" | cksum | awk '{print $1}') % 30 ))
[ "$STAGGER" -gt 0 ] && sleep_heartbeat "$STAGGER"

while true; do
  NOW=$(now_epoch)
  state_put faucet_loop_active "$NOW"

  BLOCKED_UNTIL="$(state_get faucet_blocked_until)"
  if [ -n "$BLOCKED_UNTIL" ] && [ "$NOW" -lt "$BLOCKED_UNTIL" ] 2>/dev/null; then
    REM=$(( BLOCKED_UNTIL - NOW ))
    sleep_heartbeat $(( REM > 60 ? 60 : REM ))
    continue
  fi

  CLAIM_NEXT_AT="$(claim_next_at_epoch)"
  if [ -n "$CLAIM_NEXT_AT" ] && [ "$CLAIM_NEXT_AT" -gt 0 ] && [ "$NOW" -lt "$CLAIM_NEXT_AT" ]; then
    REM=$(( CLAIM_NEXT_AT - NOW ))
    sleep_heartbeat $(( REM > 60 ? 60 : REM ))
    continue
  fi

  CLAIM_STATUS="$(claim_field status)"
  CLAIM_NONCE="$(claim_field nonce)"
  CLAIM_REUSABLE="$(claim_field reusable)"
  MODE="submit"
  NONCE_REUSE=""
  CLAIM_IN_FLIGHT=0
  if [ "$CLAIM_STATUS" = "queued" ]; then
    MODE="status"; CLAIM_IN_FLIGHT=1
  elif [ "$CLAIM_STATUS" = "refused" ] && [ "$CLAIM_REUSABLE" = "true" ] && [ -n "$CLAIM_NONCE" ]; then
    NONCE_REUSE="$CLAIM_NONCE"; CLAIM_IN_FLIGHT=1
  elif { [ "$CLAIM_STATUS" = "unknown" ] || [ "$CLAIM_STATUS" = "submitted_unknown" ]; } && [ -n "$CLAIM_NONCE" ]; then
    NONCE_REUSE="$CLAIM_NONCE"; CLAIM_IN_FLIGHT=1
  fi

  DIRECT_BLOCKED="$(state_get faucet_direct_blocked_until)"
  DIRECT_LOCKED=0
  if [ -n "$DIRECT_BLOCKED" ] && [ "$NOW" -lt "$DIRECT_BLOCKED" ] 2>/dev/null; then
    DIRECT_LOCKED=1
  fi

  # Egress choice. An in-flight/reusable claim keeps its egress so a
  # queue-busy resend is truly unchanged. A fresh claim uses direct unless
  # the direct IP is ip-locked, then a random non-cooled proxy.
  PROXY=""
  PROXY_KEY=""
  STICKY="$(state_get faucet_egress_key)"
  # Sticky egress is absolute for an in-flight/reusable claim: if the
  # sticky proxy is cooled or missing from the list (or sticky direct
  # is ip-locked), WAIT for it instead of falling through to a
  # different egress, which would break same-nonce+same-egress.
  if [ "$CLAIM_IN_FLIGHT" = "1" ] && [ -n "$STICKY" ]; then
    if [ "$STICKY" != "direct" ]; then
      if proxy_is_cooled "$STICKY"; then
        log "faucet-loop: sticky proxy $STICKY cooled — waiting for same egress (no fallthrough)"
        sleep_heartbeat 60
        continue
      fi
      PROXY="$(proxy_by_key "$STICKY" || true)"
      if [ -z "$PROXY" ]; then
        log "faucet-loop: sticky proxy $STICKY not in proxy list — waiting (no fallthrough to direct)"
        sleep_heartbeat 60
        continue
      fi
      PROXY_KEY="$STICKY"
    elif [ "$DIRECT_LOCKED" = "1" ]; then
      log "faucet-loop: sticky direct egress ip-locked — waiting for same egress (no proxy switch)"
      sleep_heartbeat 60
      continue
    fi
  fi
  if [ -z "$PROXY" ] && [ "$DIRECT_LOCKED" = "1" ]; then
    PROXY="$(proxy_next || true)"
    if [ -z "$PROXY" ]; then
      REM=$(( DIRECT_BLOCKED - NOW ))
      log "faucet-loop: direct IP locked and all proxies cooled — waiting"
      sleep_heartbeat $(( REM > 60 ? 60 : REM ))
      continue
    fi
    PROXY_KEY="${PROXY##*@}"
  fi
  if [ -n "$PROXY" ]; then
    state_put faucet_egress_key "$PROXY_KEY"
    VIA="proxy $PROXY_KEY"
  else
    state_put faucet_egress_key "direct"
    VIA="direct"
  fi

  if [ -n "$NONCE_REUSE" ]; then NONCE="$NONCE_REUSE"; else NONCE="$(next_nonce)"; fi
  if [ "$MODE" = "status" ]; then
    SCRIPT_ARGS=(--status); LOG_NONCE="$CLAIM_NONCE"
  else
    SCRIPT_ARGS=(--submit --nonce "$NONCE"); LOG_NONCE="$NONCE"
  fi
  PRE_BALANCE="$(state_get balance)"

  RC=0
  if [ -n "$PROXY" ]; then
    OUT="$(FLOP_PW="$PW" timeout 180 env HTTPS_PROXY="http://$PROXY" HTTP_PROXY="http://$PROXY" \
      node "$BASE_DIR/claim-async-faucet.mjs" "${SCRIPT_ARGS[@]}" \
      --keystore "$KEYSTORE_FILE" --password-env FLOP_PW --address "$ADDR" 2>&1)" || RC=$?
  else
    OUT="$(FLOP_PW="$PW" timeout 180 \
      node "$BASE_DIR/claim-async-faucet.mjs" "${SCRIPT_ARGS[@]}" \
      --keystore "$KEYSTORE_FILE" --password-env FLOP_PW --address "$ADDR" 2>&1)" || RC=$?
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
                d = json.loads(line); break
            except Exception:
                pass
if not isinstance(d, dict) or ("status" not in d and "ok" not in d):
    print("0||||||||||||")
else:
    def clean(v):
        return "" if v is None else str(v).replace("|", " ").replace("\n", " ")
    ok = "true" if d.get("ok") is True else "false"
    print("|".join(["1", ok, clean(d.get("status")), clean(d.get("reason")),
      clean(d.get("reasonCode")), clean(d.get("queue")), clean(d.get("action")),
      clean(d.get("retry_after_seconds")), clean(d.get("next_eligible_at")),
      clean(d.get("next_free_at")), "true" if d.get("reusable") is True else "false",
      clean(d.get("claim_status")), clean(d.get("amount_flop"))]))
' 2>/dev/null || printf '0||||||||||||')"

  IFS='|' read -r HAS_JSON J_OK J_STATUS J_REASON J_REASON_CODE J_QUEUE J_ACTION J_RETRY J_NEXT_ELIG J_NEXT_FREE J_REUSABLE J_CLAIM J_AMOUNT <<< "$PARSED"
  J_EFFECTIVE_REASON="${J_REASON_CODE:-$J_REASON}"
  J_EFFECTIVE_REASON="$(printf '%s' "$J_EFFECTIVE_REASON" | tr '[:upper:]' '[:lower:]')"

  if [ "$HAS_JSON" = "1" ]; then
    log "faucet-loop: [async] $MODE shot [$VIA] nonce=$LOG_NONCE ok=$J_OK status=$J_STATUS reason=$J_EFFECTIVE_REASON queue=$J_QUEUE retry_after=$J_RETRY claim=$J_CLAIM reusable=$J_REUSABLE next_elig=$J_NEXT_ELIG next_free=$J_NEXT_FREE"
  else
    log "faucet-loop: [async] $MODE shot [$VIA] nonce=$LOG_NONCE rc=$RC no_json"
  fi

  # Grant: strict ok:true + HTTP 200, then verify a balance delta. A
  # pre-existing balance alone is not proof (phantom-grant hole).
  if [ "$J_OK" = "true" ] && [ "$J_STATUS" = "200" ]; then
    sleep_heartbeat 60
    MF_FREE="$(mintfleet_free)"
    VERIFIED="$(python3 -c 'import sys
pre, free, amount = sys.argv[1:4]
try: free_f = float(free)
except Exception: print(1); raise SystemExit
try: amount_f = float(amount) if amount else 0
except Exception: amount_f = 0
try: pre_f = float(pre)
except Exception: pre_f = None
if amount_f > 0 and free_f >= amount_f * 0.5: print(1)
elif pre_f is not None and free_f - pre_f >= 0.1: print(1)
elif pre_f is None and free_f > 0: print(1)
else: print(0)' "$PRE_BALANCE" "$MF_FREE" "$J_AMOUNT" 2>/dev/null || echo 1)"
    state_del faucet_egress_key
    if [ "$VERIFIED" = "0" ]; then
      log "faucet-loop: GRANT UNVERIFIED via [$VIA] (ok=true 200 but no balance delta; pre=$PRE_BALANCE mintfleet_free=$MF_FREE amount=$J_AMOUNT) — not parking, will keep claiming"
      rm -f "$STATE_DIR/faucet_claim.json"
      pace_sleep 30
      continue
    fi
    state_put last_grant "$NOW"
    state_put faucet_blocked_until "$(( NOW + GRANT_PAUSE_SECS ))"
    rm -f "$STATE_DIR/faucet_claim.json"
    log "faucet-loop: GRANT landed via [$VIA] (amount=$J_AMOUNT mintfleet_free=$MF_FREE) — pausing ${GRANT_PAUSE_SECS}s, then spend/cap rules govern (no local 24h park)"
    sleep_heartbeat "$GRANT_PAUSE_SECS"
    continue
  fi

  if [ "$J_STATUS" = "200" ] && [ "$J_OK" != "true" ]; then
    log "faucet-loop: WARN status=200 with ok!=true via [$VIA] nonce=$LOG_NONCE reason=$J_EFFECTIVE_REASON claim=$J_CLAIM"
  fi

  # Terminal non-reusable refusals release the sticky egress. Queued,
  # unknown and reusable refusals keep it for the unchanged resend/poll.
  if [ "$J_CLAIM" = "refused" ] && [ "$J_REUSABLE" != "true" ]; then
    state_del faucet_egress_key
  fi

  IS_IP_LOCK=0
  case "$J_EFFECTIVE_REASON" in
    ip_cooldown|ip_range_cooldown|ip_funded|ip_rate_limit) IS_IP_LOCK=1 ;;
  esac

  RETRY_NUM="${J_RETRY:-30}"
  case "$RETRY_NUM" in (*[!0-9]*|'') RETRY_NUM=30;; esac

  # Status-0 is a LOCAL error from the claim script (claim_lock_busy,
  # no_pending_claim, keystore/address mismatch — the request never
  # reached the faucet through the proxy), and no-JSON means the
  # outcome is unknown with the nonce preserved. Neither may cool
  # the proxy fleet-wide or drop the sticky egress: keep same
  # nonce+egress and retry at pace. (Previously every status-0
  # cooled a healthy proxy 900s for the whole fleet.)
  if [ "$HAS_JSON" != "1" ] || [ -z "$J_STATUS" ] || [ "$J_STATUS" = "0" ]; then
    log "faucet-loop: status=${J_STATUS:-none} reason=${J_EFFECTIVE_REASON:-no_json} via [$VIA] rc=$RC — local/unknown error, proxy NOT cooled, egress kept"
    pace_sleep 30
    continue
  fi

  if [ "$J_STATUS" = "429" ]; then
    if [ "$IS_IP_LOCK" = "1" ]; then
      CD="$RETRY_NUM"
      [ "$CD" -lt 30 ] && CD=30
      [ "$CD" -gt 86400 ] && CD=86400
      if [ -n "$PROXY" ]; then
        proxy_cooldown_set "$PROXY_KEY" "$(( NOW + CD ))" "$NOW" "429_$J_EFFECTIVE_REASON"
        log "faucet-loop: proxy $PROXY_KEY 429/$J_EFFECTIVE_REASON — cooled ${CD}s fleet-wide and rotating after pace"
      else
        state_put faucet_direct_blocked_until "$(( NOW + CD ))"
        log "faucet-loop: direct 429/$J_EFFECTIVE_REASON — direct blocked ${CD}s, proxy rotation next"
      fi
      state_del faucet_egress_key
      pace_sleep 30
    else
      # addr_rate_limit / daily_cap / agent_daily_cap / unknown 429:
      # same nonce, same egress, honour Retry-After/nextAt. Rotating IP
      # does not change an address/shared/wallet cap.
      WAIT="$RETRY_NUM"
      [ "$WAIT" -lt 30 ] && WAIT=30
      [ "$WAIT" -gt 300 ] && WAIT=300
      log "faucet-loop: 429/$J_EFFECTIVE_REASON via [$VIA] — same nonce/egress, waiting ${WAIT}s (nextAt gate applies after)"
      pace_sleep "$WAIT"
    fi
    continue
  fi

  # Only agent_spend_missing gets the spend-gate backoff. Any other
  # 403 is a different refusal and must not set needs-spend or park
  # claiming for 300s+.
  if [ "$J_EFFECTIVE_REASON" = "agent_spend_missing" ]; then
    WAIT="$RETRY_NUM"
    [ "$WAIT" -lt 300 ] && WAIT=300
    state_put faucet_blocked_until "$(( NOW + WAIT ))"
    state_put faucet_needs_spend "$NOW"
    log "faucet-loop: 403 agent_spend_missing — backing off ${WAIT}s until a settled spend clears the gate"
    pace_sleep 30
    continue
  fi

  if [ "$J_STATUS" = "403" ]; then
    log "faucet-loop: 403 reason=$J_EFFECTIVE_REASON via [$VIA] — not spend-missing, no needs-spend backoff"
    pace_sleep "$RETRY_NUM"
    continue
  fi

  if [ "$J_STATUS" = "401" ]; then
    state_put faucet_blocked_until "$(( NOW + 3600 ))"
    log "faucet-loop: 401 signature/auth refusal — pausing claims 3600s; check keystore/address"
    pace_sleep 30
    continue
  fi

  if [ "$J_STATUS" = "503" ] || [ "$J_EFFECTIVE_REASON" = "faucet_busy" ]; then
    WAIT="$RETRY_NUM"
    [ "$WAIT" -lt 30 ] && WAIT=30
    [ "$WAIT" -gt 300 ] && WAIT=300
    pace_sleep "$WAIT"
    continue
  fi

  # Queued polls, caps with nextAt, and every other outcome still obey
  # the 30s floor. The claim nextAt gate at the top handles longer waits.
  pace_sleep "$RETRY_NUM"
done
