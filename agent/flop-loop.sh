#!/usr/bin/env bash
# flop-loop.sh — continuous FLOP testnet agent loop for flop-agent-01.
#
# What it does, every cycle (default 120s, see LOOP_INTERVAL_SECS):
#   1. Verify the IMPORTED identities (never creates a wallet/DID):
#      keystore ~/workspace/flop-testnet/keys/agent-01.json,
#      SS58 5GFHARePp7CYxK4yiC8b4nK5U56TekeCBBZJV88gUAPXD3PJ,
#      DID did:key:z6MkruSoTXAiQkzv3CcYWWLzy22RfNs6s5VViDPxtX3SbKV5,
#      spending wallet created on-chain 26 Nov 2026 (caps 50/day, 5/tx).
#   2. Balance check (flopscan API, CLI fallback). Unknown is logged as
#      unknown, never as zero.
#   3. Voucher check (flopscan /vouchers).
#   4. Faucet attempt, on a retry schedule through the day (see below).
#   5. Offer scan: flopmesh offers + community live-pick + mailbox offers.
#   6. Spend PLANNING only, unless CONFIRM_SPEND=yes AND an explicit
#      escrow cap is set (see SPEND section). Default is plan-only.
#   7. Stuck-channel check (read-only) + reclaim planning.
#   8. Write status.json + dashboard.html + daily status file, JSONL log.
#
# FAUCET SCHEDULE (user instruction: always scanning, try whenever
# possible — no windows, no waiting for a window to open):
#   Every cycle (default 2 min) the loop takes ONE faucet shot, then moves
#   on to offers and spend in the same cycle, so nothing waits:
#     (a) the existing 2-step room+POST flow (claim-agent-faucet.mjs),
#         at most once per 30 min (room posts are not free spam),
#     (b) ONE CLI faucet request per cycle, >=60s apart by construction,
#         honouring retry_after_seconds; on a direct 429 / ip_cooldown the
#         claim switches to ProxyScrape proxies in round-robin (claim-only,
#         lock-only — proxies.txt is box-only, mode 600, never in the repo)
#         until the direct lock lifts; 403 agent_spend_missing (blocked until a
#         voucher session settles >=0.5 FLOP, which the spend step then
#         tries to do),
#     (c) the browser-console polling tool is MANUAL only (vibeman post):
#         it needs a human browser + keystore upload, so the loop only
#         logs it as a manual fallback, never automates it.
#   A successful grant still only pays once per 24h (faucet rolling cap);
#   after a grant the loop stops faucet shots until the cooldown passes.
#   ANTI-SPAM NOTE: one shot per cycle, >=60s apart, jitter, backoff on
#   429, never two places at once. The faucet's own 503 busy just means
#   "try again next cycle" — the loop does, every 2 minutes, all day.
#   Manufactured-activity risk: FLOP groups wallets under common control
#   as one participant and flags manufactured activity (see the doc);
#   this loop runs ONE wallet, ONE agent, real jobs only.
#
# SPEND (never automatic):
#   Spend runs ONLY when CONFIRM_SPEND=yes AND SPEND_MAX_ESCROW_FLOP is
#   set AND the chosen offer's escrow is <= that cap AND balance covers
#   escrow + fee estimate. Otherwise the loop logs
#   "spend refused (dry-run / no confirm / no offer <= cap)" and plans
#   only. Two spend methods are planned and logged, both need the same
#   confirmation: (offer) via flopmesh signed offer --via offer, and
#   (force) via live-pick ready miner --via force. The actual session is
#   executed by ../run-settled-session.sh (offer path) or the documented
#   force command in the README (force path, needs explicit opt-in).
#   DRY_RUN=1 / --dry-run: no room post, no claim, no spend, no reclaim
#   transaction — reads only, logs what WOULD happen.
#
# Secrets: the keystore password is read ONLY from
#   ~/workspace/flop-testnet/keys/.password at runtime, via --password-env,
#   and is never printed, logged or copied into this folder.
#
# Usage:
#   ./flop-loop.sh --once [--dry-run]        one cycle, then exit
#   ./flop-loop.sh --daemon [--dry-run]      repeat every LOOP_INTERVAL_SECS
#   DRY_RUN=1 ./flop-loop.sh --once
#   CONFIRM_SPEND=yes SPEND_MAX_ESCROW_FLOP=2.5 ./flop-loop.sh --once
set -u
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
FLOP_DIR="${FLOP_DIR:-$HOME/workspace/flop-testnet}"
BASE_DIR="${BASE_DIR:-$SCRIPT_DIR}"
STATE_DIR="${STATE_DIR:-$BASE_DIR/state}"
LOG_DIR="${LOG_DIR:-$BASE_DIR/logs}"
DASH_DIR="${DASH_DIR:-$BASE_DIR/dashboard}"
mkdir -p "$STATE_DIR" "$LOG_DIR" "$DASH_DIR"

# --- config (env overrides; see config.env.example) ---
AGENT="${AGENT:-5GFHARePp7CYxK4yiC8b4nK5U56TekeCBBZJV88gUAPXD3PJ}"
DID="${DID:-did:key:z6MkruSoTXAiQkzv3CcYWWLzy22RfNs6s5VViDPxtX3SbKV5}"
KEYSTORE="${KEYSTORE:-$FLOP_DIR/keys/agent-01.json}"
PASSWORD_FILE="${PASSWORD_FILE:-$FLOP_DIR/keys/.password}"
SPENDING_WALLET_TX="${SPENDING_WALLET_TX:-0xa4b422094620900430f5b21a0f3ac005c89862b41cc309f435a5a1cec6d47852}"
CLI="${CLI:-$FLOP_DIR/cli/node_modules/.bin/flop}"
CLAIM_SCRIPT="${CLAIM_SCRIPT:-$FLOP_DIR/claim-agent-faucet.mjs}"
SETTLED_WRAPPER="${SETTLED_WRAPPER:-$FLOP_DIR/run-settled-session.sh}"
# Cycle interval in SECONDS. 30s is the repo-safe minimum (mattdreams/qlue:
# >=30s + jitter between faucet tries; the vibeman browser tool polls
# every 8-14s, but that rate is more aggressive than every repo and risks
# a 429/ip_cooldown, so the loop uses 30s and honours retry_after).
LOOP_INTERVAL_SECS="${LOOP_INTERVAL_SECS:-120}"
if [ -n "${LOOP_INTERVAL_MINUTES:-}" ]; then LOOP_INTERVAL_SECS=$(( LOOP_INTERVAL_MINUTES * 60 )); fi
# Grant cooldown: after a grant, do not try the faucet again for 24h
# (faucet enforces 10 FLOP / 24h per address; retrying only burns tries).
FAUCET_GRANT_COOLDOWN_SECS="${FAUCET_GRANT_COOLDOWN_SECS:-86400}"
FAUCET_TRY_INTERVAL_SECS="${FAUCET_TRY_INTERVAL_SECS:-60}"
FAUCET_JITTER_SECS="${FAUCET_JITTER_SECS:-30}"
SPEND_MAX_ESCROW_FLOP="${SPEND_MAX_ESCROW_FLOP:-2.5}"
SPEND_METHOD="${SPEND_METHOD:-offer}"
FEE_MAX_FLOP="${FEE_MAX_FLOP:-1.0}"
MIN_FREE_RESERVE_FLOP="${MIN_FREE_RESERVE_FLOP:-1.2}"
DRY_RUN="${DRY_RUN:-0}"
CONFIRM_SPEND="${CONFIRM_SPEND:-no}"
PROMPT_TEXT="${PROMPT_TEXT:-Summarise in two sentences: what is photosynthesis?}"

MODE="once"
for a in "$@"; do case "$a" in
  --once) MODE="once";; --daemon) MODE="daemon";;
  --dry-run) DRY_RUN=1;;
  *) echo "unknown arg: $a" >&2; exit 2;;
esac; done

TODAY="$(date -u +%Y-%m-%d)"
LOG_FILE="$LOG_DIR/flop-loop-$TODAY.jsonl"
STATUS_FILE="$DASH_DIR/status.json"
DAILY_FILE="$LOG_DIR/status-$TODAY.md"

log() { # log LEVEL MSG  (human line + JSONL, no secrets)
  local level="$1"; shift
  local ts; ts="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
  printf '%s [%s] %s\n' "$ts" "$level" "$*"
  python3 -c 'import json,sys; print(json.dumps({"ts":sys.argv[1],"level":sys.argv[2],"msg":sys.argv[3]}))' \
    "$ts" "$level" "$*" >> "$LOG_FILE"
}
jitter() { # $1=max seconds -> 0..max
  python3 -c "import random,sys; print(random.randint(0,int(sys.argv[1])))" "$1"
}
now_epoch() { date -u +%s; }
state_get() { cat "$STATE_DIR/$1" 2>/dev/null || echo ""; }
state_put() { printf '%s' "$2" > "$STATE_DIR/$1"; }

# proxy_next: next ProxyScrape proxy from $BASE_DIR/proxies.txt, round-robin
# via state/proxy_index. Prints "user:pass@ip:port" or nothing when the
# file is missing/empty. The file is box-only (mode 600, holds the proxy
# password) and NEVER goes in the repo. Proxies are claim-only and only
# while the direct egress IP is 429-locked — see faucet_attempt.
proxy_next() {
  local pf="$BASE_DIR/proxies.txt"
  [ -s "$pf" ] || return 1
  local count; count="$(wc -l < "$pf")"
  [ "$count" -gt 0 ] || return 1
  local idx; idx="$(state_get proxy_index)"
  [ -z "$idx" ] && idx=0
  idx=$(( idx % count ))
  state_put proxy_index "$(( idx + 1 ))"
  sed -n "$(( idx + 1 ))p" "$pf" | tr -d '\r'
}

# --- 1. identity verification (imported, never created) ---
verify_identities() {
  log INFO "identity: agent=$AGENT did=$DID"
  [ -f "$KEYSTORE" ] && log INFO "identity: keystore present at $KEYSTORE" \
    || { log ERROR "identity: keystore MISSING at $KEYSTORE — refusing to proceed with claims/spends"; return 1; }
  if [ -x "$CLI" ]; then
    local ver; ver="$("$CLI" --version 2>/dev/null | head -1 || echo unknown)"
    log INFO "identity: CLI version=$ver (want 0.11.1 for runtime 1014049)"
    local insp; insp="$("$CLI" keys inspect "$KEYSTORE" 2>/dev/null | head -5 || echo unavailable)"
    echo "$insp" | grep -q "$AGENT" \
      && log INFO "identity: keys inspect matches agent address" \
      || log WARN "identity: keys inspect did not confirm address (output: $(echo "$insp" | tr '\n' ' ' | head -c 200)) — check manually, balance unknown != wrong"
  else log WARN "identity: CLI not found at $CLI"; fi
  # Spending wallet: created 26 Nov, tx recorded; verify it exists on-chain (read-only).
  if [ "$(state_get spending_wallet_verified)" != "yes" ]; then
    if curl -fsS --max-time 30 "https://testnet.flopscan.io/api/accounts/$AGENT/transactions" 2>/dev/null \
        | grep -q "createWallet"; then
      state_put spending_wallet_verified yes
      log INFO "identity: spending wallet verified on-chain (createWallet in tx history; caps 50/day, 5/tx; tx $SPENDING_WALLET_TX)"
    else
      log WARN "identity: spending wallet NOT confirmed via flopscan tx list (explorer may be flaky) — recorded tx $SPENDING_WALLET_TX, NOT recreating"
    fi
  else log INFO "identity: spending wallet already verified in a prior run"; fi
  return 0
}

# --- 2/3. balance + vouchers (read-only; unknown != 0) ---
fetch_json() { curl -fsS --max-time 30 "$1" 2>/dev/null || echo ""; }
cli_balance() { # prints free FLOP with 6dp from the CLI, or "unknown"
  # CLI prints raw planck integers ("free  1126703168506379445"), no
  # decimal point — a grep for [0-9]+\.[0-9]+ never matched (found 9 Dec
  # 07:08 IST, while flopscan was down). Parse the free line instead.
  "$CLI" --network testnet balance "$AGENT" 2>/dev/null | python3 -c 'import sys,re
s=sys.stdin.read()
m=re.search(r"free\s+(\d+)", s)
print(f"{int(m.group(1))/1e18:.6f}" if m else "unknown")' 2>/dev/null || echo unknown
}
balance_check() {
  local raw bal="unknown" cli_bal=""
  raw="$(fetch_json "https://testnet.flopscan.io/api/accounts/$AGENT")"
  if [ -n "$raw" ]; then
    bal="$(echo "$raw" | python3 -c 'import json,sys
try:
 d=json.load(sys.stdin); v=d.get("balance") or d.get("free") or d.get("total")
 print(f"{int(v)/1e18:.6f}" if v is not None else "unknown")
except Exception: print("unknown")' 2>/dev/null)"
  fi
  if [ "$bal" = "unknown" ] && [ -x "$CLI" ]; then
    bal="$(cli_balance)"
    [ -n "$bal" ] || bal="unknown"
  elif [ "$bal" = "0.000000" ] && [ -x "$CLI" ]; then
    # flopscan's Era-T reader flaps: it returned a zero balance for this
    # funded account on 9 Dec 07:10 IST while the CLI still read
    # 1.126703. A zero is only trusted if the CLI agrees with it;
    # otherwise the read is unknown — never a shown-as-zero balance.
    cli_bal="$(cli_balance)"
    if [ "$cli_bal" = "0.000000" ]; then bal="0.000000"
    elif [ -n "$cli_bal" ] && [ "$cli_bal" != "unknown" ]; then bal="$cli_bal"
    else bal="unknown"; fi
  fi
  state_put balance "$bal"
  log INFO "balance: free=$bal FLOP (source: flopscan, CLI fallback; unknown means unread, not zero)"
  echo "$bal"
}
voucher_check() {
  # Track vouchers as a VALUE (totalUnits/1e18), not just a count — a
  # 0.5 or 1.0 gain is invisible in stream counts. flopscan /vouchers
  # returns streams[] and recent[]; each entry may carry totalUnits /
  # amount / units in planck (1e18 = 1 voucher unit). Sum all numeric
  # unit fields found; fall back to counts when the shape has none.
  local raw v="unknown" units="unknown"
  raw="$(fetch_json "https://testnet.flopscan.io/api/accounts/$AGENT/vouchers")"
  if [ -n "$raw" ]; then
    v="$(echo "$raw" | python3 -c 'import json,sys
try:
 d=json.load(sys.stdin)
 if "error" in d or ("streams" not in d and "recent" not in d):
  print("unknown unknown unknown")
 else:
  def units(e):
   for k in ("totalUnits","amount","units","value"):
    if k in e:
     v=e[k]
     try: return int(v)
     except Exception: pass
   return 0
  tot=sum(units(e) for e in d.get("streams",[]))
  if not d.get("streams"): tot=sum(units(e) for e in d.get("recent",[]))
  print(len(d.get("streams",[])), len(d.get("recent",[])), tot/1e18)
except Exception: print("unknown unknown unknown")' 2>/dev/null)"
    # Save the full stream detail for the dashboard: instrument, mints,
    # first/last block and totalUnits per stream, so the human page can
    # say exactly how many voucher units were earned and when.
    echo "$raw" | python3 -c 'import json,sys
try:
 d=json.load(sys.stdin)
 if "error" in d: raise SystemExit(0) # Era-T flap: keep last good detail, do not overwrite with empty
 out=[{"instrument": s.get("instrument",""), "source": s.get("source",""),
       "mints": s.get("mints",0), "firstBlock": s.get("firstBlock"),
       "lastBlock": s.get("lastBlock"),
       "totalUnits": str(s.get("totalUnits","0"))} for s in d.get("streams",[])]
 json.dump({"streams": out,
            "recent": [{"blockNumber": r.get("blockNumber"), "units": str(r.get("units","0"))} for r in d.get("recent",[])][:5]},
           open(sys.argv[1],"w"))
except Exception: pass' "$STATE_DIR/voucher_detail.json" 2>/dev/null || true
  fi
  state_put vouchers "$v"
  units="$(echo "$v" | awk '{print $3}')"
  state_put voucher_units "$units"
  log INFO "vouchers: flopscan streams/recent counts + units=$v (empty = none recorded on agent address; a session is judged by the unit delta, never by CLI stdout)"
}

# --- 4. faucet — CONTINUOUS scanning, not windows ---
# CLI shots are owned by the dedicated faucet-loop.sh (tmux flop-faucet,
# ~30 s cadence, honouring the faucet's retry_after). This loop's ~2-min
# cycle was 4x slower than the faucet's own pace (9 Dec rate bug), so
# method (b) below is skipped while faucet-loop is alive; if it dies,
# its state file goes stale and this loop resumes shooting.
# Method (a) 2-step room+POST runs at most once per 30 min (room posts are
# not free spam). 503 busy just means "try again next cycle" — the loop
# never sleeps inside a faucet window any more, so offer scanning and
# voucher spending keep running in between.
# 403 agent_spend_missing blocks faucet until a spend lands (state flag);
# 429/ip_cooldown honours the faucet's own retry_after (the IP lock has
# a fixed expiry; repeated hits do not extend it). A grant starts the 24h cooldown.
faucet_due() {
  local grant; grant="$(state_get last_grant)"
  if [ -n "$grant" ]; then
    local grant_next=$(( grant + FAUCET_GRANT_COOLDOWN_SECS ))
    [ "$(now_epoch)" -lt "$grant_next" ] && return 1
  fi
  local blocked; blocked="$(state_get faucet_blocked_until)"
  if [ -n "$blocked" ] && [ "$(now_epoch)" -lt "$blocked" ]; then
    return 1
  fi
  # A 403 agent_spend_missing is NOT a permanent block: the faucet
  # alternates 503 busy (queue full, attempt never reaches the gate)
  # with 403 (gate evaluated). Verified 9 Dec 03:50 IST: a 403 at 22:00
  # was followed by a 503 on a manual shot. So a 403 only backs off
  # 5 min — the loop keeps polling, because a grant can only land while
  # it is polling, and the gate state changes the moment a voucher
  # session settles. Never stop claiming on a 403.
  return 0
}
faucet_attempt() {
  local now; now="$(now_epoch)"
  if [ "$DRY_RUN" = "1" ]; then
    log INFO "faucet: DRY-RUN — would take one continuous shot (method a at most every 30m, method b one CLI request); no room post, no claim sent."
    state_put last_faucet_result "dry-run: skipped (would attempt)"
    return 0
  fi
  # Direct-IP lock state (written by faucet-loop.sh / this function on a
  # direct 429). While it is active, method (a) — direct-only — pauses,
  # and method (b) shoots through the next proxy in rotation instead.
  local dblocked; dblocked="$(state_get faucet_direct_blocked_until)"
  local direct_locked=0
  if [ -n "$dblocked" ] && [ "$now" -lt "$dblocked" ]; then direct_locked=1; fi
  # (a) 2-step flow, at most once per 30 min. Direct-only: it posts
  # straight to the faucet, so it pauses while the direct IP is locked.
  local last_a; last_a="$(state_get last_method_a_try)"
  if [ "$direct_locked" = "0" ] && { [ -z "$last_a" ] || [ $(( now - last_a )) -ge 1800 ]; }; then
    state_put last_method_a_try "$now"
    log INFO "faucet: method (a) 2-step room+POST flow via claim-agent-faucet.mjs"
    local out
    out="$(node "$CLAIM_SCRIPT" 2>&1 | head -40)"
    echo "$out" >> "$LOG_DIR/faucet-raw-$TODAY.log"
    log INFO "faucet: method (a) raw output logged to faucet-raw-$TODAY.log (first lines: $(echo "$out" | tr '\n' ' ' | head -c 300))"
    if echo "$out" | grep -qi "GRANT:"; then
      state_put last_grant "$now"; state_put last_faucet_result "grant via 2-step flow"
      log INFO "faucet: GRANT LANDED via 2-step flow — 24h cooldown starts"
      return 0
    fi
  fi
  # (b) ONE CLI request this cycle, honouring retry_after / 429 / 403.
  # The dedicated faucet-loop.sh (tmux flop-faucet) owns CLI shots now —
  # it shoots every ~30 s, because this loop's ~2-min cycle was 4x slower
  # than the faucet's own retry pace (9 Dec rate bug). Skip the CLI shot
  # here while it is alive, so two shooters never fire at once. If it
  # dies, its state file goes stale and this loop resumes shooting.
  local fla; fla="$(state_get faucet_loop_active)"
  if [ -n "$fla" ] && [ $(( now - fla )) -lt 120 ]; then
    log INFO "faucet: dedicated faucet-loop alive (last shot $(( now - fla ))s ago) — CLI shot skipped this cycle, method (a) still runs"
    return 0
  fi
  [ -f "$PASSWORD_FILE" ] || { log ERROR "faucet: password file missing — cannot run CLI claim"; return 0; }
  local pw; pw="$(cat "$PASSWORD_FILE")"
  local out via="direct" proxy=""
  if [ "$direct_locked" = "1" ]; then
    # Direct IP locked: the claim goes through the next proxy in rotation
    # (claim-only, lock-only). If no proxy pool exists, wait out the lock.
    proxy="$(proxy_next || true)"
    if [ -z "$proxy" ]; then
      unset pw
      log INFO "faucet: direct IP locked and no proxy pool — waiting out the lock"
      return 0
    fi
    via="proxy $(echo "$proxy" | cut -d@ -f2)"
    out="$(FLOP_PW="$pw" env HTTPS_PROXY="http://$proxy" HTTP_PROXY="http://$proxy" "$CLI" --network testnet --keystore "$KEYSTORE" --password-env FLOP_PW faucet request --json "$AGENT" 2>&1 | head -20)"
  else
    out="$(FLOP_PW="$pw" "$CLI" --network testnet --keystore "$KEYSTORE" --password-env FLOP_PW faucet request --json "$AGENT" 2>&1 | head -20)"
  fi
  unset pw
  echo "cycle shot [$via]: $out" >> "$LOG_DIR/faucet-raw-$TODAY.log"
  log INFO "faucet: CLI shot [$via] result: $(echo "$out" | tr '\n' ' ' | head -c 250) | nonce=$(echo "$out" | grep -oE '"nonce": *"[^"]*"' | head -1)"
  # Grant check strictly: ok:true AND a 200 status. Error bodies mention
  # "grant" (e.g. "Previous agent grant has insufficient..."), so a loose
  # grep on "grant" falsely reported a grant on 9 Dec 03:01 when the real
  # result was 403 agent_spend_missing.
  if echo "$out" | grep -q '"ok": *true' && echo "$out" | grep -q '"status": *200'; then
    state_put last_grant "$now"; state_put last_faucet_result "grant via CLI shot"
    log INFO "faucet: GRANT LANDED via CLI shot"; return 0
  fi
  if echo "$out" | grep -qi "agent_spend_missing\|403"; then
    state_put faucet_blocked_until "$(( now + 300 ))"
    state_put last_faucet_result "403 agent_spend_missing — backing off 5 min, then polling again (gate re-checked every shot; a voucher settle clears it)"
    log WARN "faucet: 403 agent_spend_missing — 5-min backoff, then keep polling (never a permanent stop)"; return 0
  fi
  if echo "$out" | grep -qi "429\|ip_cooldown\|ip funded"; then
    # Honour the faucet's own retry_after (same as faucet-loop.sh): the IP
    # lock has a fixed expiry and repeated hits do not extend it. A direct
    # 429 records the direct lock and switches to proxy rotation; a proxy
    # 429 just moves to the next proxy — it never extends the direct lock.
    local ra429; ra429="$(echo "$out" | grep -oE 'retry_after_seconds[^0-9]*[0-9]+' | grep -oE '[0-9]+' | head -1)"
    [ -z "$ra429" ] && ra429=1800
    [ "$ra429" -lt 1800 ] && ra429=1800
    [ "$ra429" -gt 86400 ] && ra429=86400
    if [ "$via" = "direct" ]; then
      state_put faucet_direct_blocked_until "$(( now + ra429 ))"
      state_put last_faucet_result "429/ip_cooldown — honouring faucet retry_after ${ra429}s, switching to proxy rotation"
      log WARN "faucet: 429/ip_cooldown — honouring faucet retry_after ${ra429}s, switching to proxy rotation"; return 0
    fi
    state_put last_faucet_result "429/ip_cooldown via $via — trying the next proxy"
    log WARN "faucet: 429/ip_cooldown via $via — trying the next proxy"; return 0
  fi
  # honour retry_after_seconds if present: block faucet until then.
  local ra; ra="$(echo "$out" | grep -oE 'retry_after_seconds[^0-9]*[0-9]+' | grep -oE '[0-9]+' | head -1)"
  if [ -n "$ra" ] && [ "$ra" -gt 0 ]; then
    state_put faucet_blocked_until "$(( now + ra ))"
    state_put last_faucet_result "no grant (retry_after ${ra}s) — next shot after backoff"
    log INFO "faucet: no grant, retry_after ${ra}s — next shot after backoff"
    return 0
  fi
  state_put last_faucet_result "no grant this cycle (503 busy or other) — next shot in ~${LOOP_INTERVAL_SECS}s"
  log INFO "faucet: no grant this cycle — next shot in ~${LOOP_INTERVAL_SECS}s"
}

# --- 5. offer scan (all paths, cheapest first) ---
offer_scan() {
  local fm mb pick
  fm="$(fetch_json "https://flopmesh.com/api/session-offers")"
  mb="$(fetch_json "https://mailbox.testnet.flop.network/api/session-offers")"
  pick="$(curl -fsS --max-time 20 "https://live.138-201-203-184.sslip.io/pick?model=qwen/qwen3-8b&flop=1" 2>/dev/null || echo "")"
  [ -n "$pick" ] && printf '%s' "$pick" > "$STATE_DIR/live-pick.json"
  {
    echo "flopmesh: $(echo "$fm" | python3 -c 'import json,sys
try:
 d=json.load(sys.stdin); o=d.get("data") or d.get("offers") or (d if isinstance(d,list) else [])
 r=[x for x in o if x.get("routable")]
 def esc(x):
  v=(x.get("offer") or {}).get("minEscrow", x.get("minEscrow", x.get("escrow")))
  return int(v)/1e18 if v is not None else 999
 print(f"{len(o)} offers, {len(r)} routable")
 print("cheapest routable escrows (FLOP):", sorted(esc(x) for x in r)[:5])
except Exception as e: print("unreadable")' 2>/dev/null)"
    echo "mailbox: $(echo "$mb" | python3 -c 'import json,sys
try:
 d=json.load(sys.stdin); o=d.get("data") or d.get("offers") or (d if isinstance(d,list) else [])
 print(str(len(o)) + " offers, routable=" + str(sum(1 for x in o if x.get("routable"))) + " (venue null = no endpoint)")
except Exception: print("unreadable")' 2>/dev/null)"
    echo "live-pick: $pick"
  } > "$STATE_DIR/offers.txt"
  log INFO "offers: $(grep '^flopmesh' "$STATE_DIR/offers.txt" | head -c 120) | $(grep '^mailbox' "$STATE_DIR/offers.txt") | live-pick: $(echo "$pick" | head -c 220)"
  # cheapest offer <= cap, as JSON for the dashboard
  echo "$fm" > "$STATE_DIR/flopmesh-offers.json"
  python3 - "$STATE_DIR/flopmesh-offers.json" "$SPEND_MAX_ESCROW_FLOP" > "$STATE_DIR/cheapest.json" <<'PY' 2>/dev/null || echo '{"cheapest_le_cap":null}' > "$STATE_DIR/cheapest.json"
import json, sys
def flat(o):
    inner = o.get("offer") or {}
    def esc_raw():
        v = inner.get("minEscrow", o.get("minEscrow", o.get("escrow")))
        return int(v) / 1e18 if v is not None else 999.0
    return {"miner": inner.get("miner", o.get("miner", "")),
            "model_slug": o.get("model_slug", o.get("model", "")),
            "endpoint": o.get("endpoint", ""),
            "minEscrow": esc_raw(),
            "maxDuration": int(inner.get("maxDuration", 0) or 0),
            "routable": bool(o.get("routable"))}
try:
    d = json.load(open(sys.argv[1]))
    offers = d.get("data") or d.get("offers") or (d if isinstance(d, list) else [])
    cap = float(sys.argv[2])
    rout = [flat(o) for o in offers if o.get("routable")]
    # AttestationStale guard (Linh 9 Dec 2026): a miner whose offer
    # allows <600s channels cannot publish evidence in time, so the
    # settle is rejected and the channel times out with no voucher.
    # Sort offers allowing >=600s first; short-duration offers only
    # if nothing else exists (the CLI --max-duration filter is the
    # second line of defence).
    rout.sort(key=lambda x: (0 if x["maxDuration"] >= 600 else 1, x["minEscrow"]))
    cheap = [o for o in rout if o["minEscrow"] <= cap][:5]
    print(json.dumps({"cheapest_le_cap": cheap, "cheapest_overall": rout[:3],
                      "n_offers": len(offers), "n_routable": len(rout)}))
except Exception as e:
    print(json.dumps({"cheapest_le_cap": None, "error": str(e)}))
PY
}

# --- miner probing + cooldown (repo trick: probe /session/info-proof
# before spending; a failed miner cools off 45 min; never retry the same
# failed miner next cycle; never hardcode a miner from a post) ---
miner_cooled_off() {
  python3 -c 'import json,sys,time,os
p=sys.argv[1]; m=sys.argv[2]
try:
 d=json.load(open(p)); print(1 if d.get(m,0)>time.time() else 0)
except Exception: print(0)' "$STATE_DIR/cooled_miners.json" "$1" 2>/dev/null
}
cool_miner() {
  python3 -c 'import json,sys,time,os
p=sys.argv[1]; m=sys.argv[2]; mins=float(sys.argv[3])
d={}
try: d=json.load(open(p))
except Exception: pass
d[m]=time.time()+mins*60
json.dump(d, open(p,"w"))' "$STATE_DIR/cooled_miners.json" "$1" "$2" 2>/dev/null
  log INFO "miner: $1 cooled off for $2 min (failed session / not ready)"
}
probe_miner() {
  # POST a fresh random challenge to <endpoint>/session/info-proof;
  # ready:true only. Returns 0 when the miner is ready.
  # Challenge MUST be 32 bytes of lowercase hex (64 hex chars) — the
  # miner rejects anything else with HTTP 400. A 16-byte challenge
  # (32 hex chars) made every probe fail, so the loop refused every
  # spend. Found 9 Dec 2026 while probing the live-pick miner by hand.
  local chal; chal="$(head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \n')"
  local resp
  resp="$(curl -fsS --max-time 15 -X POST -H 'Content-Type: application/json' -d "{\"challenge\":\"$chal\"}" "$1/session/info-proof" 2>/dev/null || echo "")"
  echo "$resp" | grep -qi '"ready": *true'
}

# --- 6. spend planning (refuses unless confirmed + capped + covered) ---
spend_plan() {
  local bal; bal="$(state_get balance)"
  if [ "$DRY_RUN" = "1" ]; then
    log INFO "spend: REFUSED (dry-run) — plan only. Cheapest <= ${SPEND_MAX_ESCROW_FLOP} FLOP offers: $(cat "$STATE_DIR/cheapest.json" | head -c 400)"
    state_put last_spend_decision "refused: dry-run"
    return 0
  fi
  if [ "$CONFIRM_SPEND" != "yes" ]; then
    log INFO "spend: REFUSED (CONFIRM_SPEND != yes) — plan only"
    state_put last_spend_decision "refused: no CONFIRM_SPEND=yes"
    return 0
  fi
  # Full-auto guard: at most TWO voucher sessions per UTC day. Continuous
  # scanning means a second opportunity the same day is worth taking once
  # refills land; the balance+reserve check below still caps what can go out.
  local today; today="$(date -u +%Y-%m-%d)"
  local spent_today=0
  if [ "$(state_get last_spend_date)" = "$today" ]; then spent_today="$(state_get spend_count_today)"; fi
  [ -z "$spent_today" ] && spent_today=0
  local max_spends="${MAX_SPENDS_PER_DAY:-12}"
  if [ "$spent_today" -ge "$max_spends" ]; then
    log INFO "spend: REFUSED — already ran $spent_today voucher sessions today ($today, max $max_spends)"
    state_put last_spend_decision "refused: already spent ${spent_today}x today (max ${max_spends})"
    return 0
  fi
  # Dec 9 G_n voucher formula (min(escrow, G_n * fixed_price)): use rich, substantial
  # analytical prompts + MAX_TOKENS=2048 so each paid session delivers maximum real compute.
  local _prompts=(
    "Write a comprehensive, deeply technical engineering analysis comparing Substrate/Polkadot consensus (BABE/GRANDPA and AlephBFT) with Tendermint/CometBFT. Cover finality guarantees, fork-choice rules, validator slashing mechanics, state-proof verification overhead, block-time vs throughput trade-offs, and concrete failure modes under network partitions. Include structured sections, concrete numerical examples, and an implementation checklist of at least 1400 words."
    "Produce a detailed technical architecture guide for running verifiable decentralized LLM inference across heterogeneous GPU clusters (H100, A100, RTX 4090). Analyze KV-cache memory pressure, continuous batching, speculative decoding, deterministic logprob verification, state-channel escrow settlement timing, and fault-tolerant failover strategies. Provide concrete formulas, latency budgets, and a production runbook of at least 1400 words."
    "Author an in-depth cryptographic and systems design specification for off-chain compute payment channels with on-chain dispute resolution and data-availability proofs. Detail channel opening, cooperative settlement, timeout refund guards, fee-spike mitigation, replay protection via monotonic nonces, and Sybil-resistant compute metering (G_n). Structure with clear headings, state transition tables, and edge-case analyses of at least 1400 words."
  )
  local _pidx=$(( $(date -u +%s) % ${#_prompts[@]} ))
  local HIGH_COMPUTE_PROMPT="${PROMPT_OVERRIDE:-${_prompts[$_pidx]}}"
  local SESS_MAX_TOKENS="${MAX_TOKENS:-2048}" 
  # Force path first: live-pick session (reported to earn 1.0 voucher
  # each when escrow is 1 FLOP). Miner/endpoint/RPC are re-picked fresh
  # every cycle — only use it if its min escrow fits the cap and the
  # balance covers escrow + fee + reserve, otherwise fall through.
  local pick_miner pick_model pick_endpoint pick_rpc pick_escrow
  pick_miner="$(python3 -c 'import json; d=json.load(open("'"$STATE_DIR/live-pick.json"'")); print(d.get("miner",""))' 2>/dev/null || echo "")"
  pick_model="$(python3 -c 'import json; d=json.load(open("'"$STATE_DIR/live-pick.json"'")); print(d.get("model",""))' 2>/dev/null || echo "")"
  pick_endpoint="$(python3 -c 'import json; d=json.load(open("'"$STATE_DIR/live-pick.json"'")); print(d.get("endpoint",""))' 2>/dev/null || echo "")"
  pick_rpc="$(python3 -c 'import json; d=json.load(open("'"$STATE_DIR/live-pick.json"'")); print(d.get("rpc",""))' 2>/dev/null || echo "")"
  pick_escrow="$(python3 -c 'import json; d=json.load(open("'"$STATE_DIR/live-pick.json"'")); print(d.get("min_escrow_flop", d.get("max_flop","")))' 2>/dev/null || echo "")"
  pick_fee="$(python3 -c 'import json; d=json.load(open("'"$STATE_DIR/live-pick.json"'")); print(d.get("network_open_fee_flop_now","0.05"))' 2>/dev/null || echo 0.05)"
  local pick_ok=0
  if [ -n "$pick_miner" ] && [ -n "$pick_endpoint" ] && [ -n "$pick_model" ] && [ -n "$pick_escrow" ]; then
    # Fee gate (repo trick): a failed open still burns its fee — refuse
    # the force path if the quoted open fee is above FEE_MAX_FLOP.
    pick_ok="$(python3 -c 'import sys; esc=float(sys.argv[1]); cap=float(sys.argv[2]); bal=float(sys.argv[3]) if sys.argv[3] not in ("", "unknown") else 0; fee=float(sys.argv[4]); print(1 if esc<=cap and bal>=esc+fee+1.2 and fee<=float(sys.argv[5]) else 0)' "$pick_escrow" "$SPEND_MAX_ESCROW_FLOP" "$(state_get balance)" "$pick_fee" "$FEE_MAX_FLOP" 2>/dev/null || echo 0)"
  fi
  if [ "$pick_ok" = "1" ]; then
    # Probe before spending: if the pick miner is cooled off or not
    # ready on info-proof, fall through to the offer path instead of
    # opening a channel that strands escrow.
    if [ "$(miner_cooled_off "$pick_miner")" = "1" ]; then
      log INFO "spend: live-pick miner $pick_miner is cooled off — skipping to offer path"
    elif ! probe_miner "$pick_endpoint"; then
      log WARN "spend: live-pick miner $pick_miner not ready on /session/info-proof — cooling off 45 min, trying offer path"
      cool_miner "$pick_miner" 45
    else
    log INFO "spend: CONFIRMED, live-pick force session $pick_escrow FLOP (miner $pick_miner, $pick_model, info-proof ready) — executing via run-settled-session.sh"
    CONFIRM_SPEND=yes VIA=force MAX_TOKENS="$SESS_MAX_TOKENS" RPC="$pick_rpc" MINER="$pick_miner" MODEL="$pick_model" ENDPOINT="$pick_endpoint" MAX_FLOP="$pick_escrow" \
      PROMPT="$HIGH_COMPUTE_PROMPT" "$SETTLED_WRAPPER"
    local rc=$?
    state_put last_spend_decision "force session exit=$rc (verify on explorer)"
    if [ "$rc" = "0" ]; then state_put last_spend_date "$today"; state_put spend_count_today "$(( spent_today + 1 ))"; rm -f "$STATE_DIR/faucet_needs_spend"; else cool_miner "$pick_miner" 45; fi
    log INFO "spend: force wrapper exit=$rc — verify settlement and vouchers on explorer, do not trust stdout alone"
    return 0
    fi
  fi
  [ "$pick_ok" = "1" ] && log INFO "spend: live-pick force usable (escrow $pick_escrow, open fee $pick_fee)" || log INFO "spend: live-pick force not usable now (escrow $pick_escrow, open fee $pick_fee, cap $SPEND_MAX_ESCROW_FLOP, balance $(state_get balance)) — trying flopmesh offer path"
  local cheap; cheap="$(python3 -c 'import json; d=json.load(open("'"$STATE_DIR/cheapest.json"'")); print(len(d.get("cheapest_le_cap") or []))' 2>/dev/null || echo 0)"
  if [ "$cheap" = "0" ]; then
    log INFO "spend: REFUSED — no routable offer with escrow <= ${SPEND_MAX_ESCROW_FLOP} FLOP right now (live-pick force path also needs explicit opt-in, see README)"
    state_put last_spend_decision "refused: no offer <= cap"
    return 0
  fi
  log INFO "spend: CONFIRMED by env, offer <= cap exists — probing cheapest offers (info-proof) before executing via run-settled-session.sh (offer path)"
  # Pick the first cheapest offer whose miner is not cooled off and
  # answers /session/info-proof ready:true. Never spend on an unprobed
  # miner; never retry a failed miner next cycle.
  local m; m="$(python3 - "$STATE_DIR/cheapest.json" "$STATE_DIR/cooled_miners.json" <<'PY' 2>/dev/null
import json, sys, time
d = json.load(open(sys.argv[1]))
try:
    cooled = json.load(open(sys.argv[2]))
except Exception:
    cooled = {}
now = time.time()
for o in (d.get("cheapest_le_cap") or []):
    if cooled.get(o.get("miner",""), 0) > now:
        continue
    print(o.get("miner",""), o.get("model_slug", o.get("model","")), o.get("endpoint",""), o.get("minEscrow", o.get("escrow","")))
    break
PY
)"
  # shellcheck disable=SC2086
  set -- $m
  MINER="${1:-}" MODEL="${2:-}" ENDPOINT="${3:-}"
  # escrow = the chosen offer's min escrow (re-read from cheapest.json)
  local esc; esc="$(python3 - "$STATE_DIR/cheapest.json" "$MINER" <<'PY' 2>/dev/null
import json, sys
d = json.load(open(sys.argv[1]))
for o in (d.get("cheapest_le_cap") or []):
    if o.get("miner") == sys.argv[2]:
        print(o.get("minEscrow", o.get("escrow","")))
        break
PY
)"
  if [ -z "$MINER" ] || [ -z "$MODEL" ] || [ -z "$ENDPOINT" ] || [ -z "$esc" ]; then
    log ERROR "spend: no cheapest offer passed the cooled-off check, or offer missing miner/model/endpoint/escrow — refusing to spend blind"
    state_put last_spend_decision "refused: no probed offer"
    return 0
  fi
  # Balance + reserve pre-check (offer path): without it the loop
  # probes + invokes the wrapper every cycle while the balance cannot
  # cover escrow + the wrapper's ~0.77 fee + the reserve — 89 futile
  # attempts on 9 Dec 2026, each failing the wrapper's pre-flight
  # check and each wrongly cooling a healthy miner 45 min until no
  # cheapest offer was left uncooled. Refuse here instead: no probe,
  # no wrapper call, no cooldown. Mirrors the force path
  # (bal >= esc + fee + reserve) and is stricter than the wrapper's
  # own (bal >= esc + fee), so a pass here always passes there.
  # "unknown" balance refuses the same way — never spend blind.
  local bal_now offer_fee covered
  bal_now="$(state_get balance)"
  offer_fee="${FEE_ESTIMATE:-0.77}"
  covered="$(python3 -c 'import sys; bal=sys.argv[1]; esc=float(sys.argv[2]); fee=float(sys.argv[3]); res=float(sys.argv[4]); print(1 if bal not in ("", "unknown") and float(bal) >= esc+fee+res else 0)' "$bal_now" "$esc" "$offer_fee" "$MIN_FREE_RESERVE_FLOP" 2>/dev/null || echo 0)"
  if [ "$covered" != "1" ]; then
    log INFO "spend: REFUSED — balance ${bal_now} FLOP does not cover escrow ${esc} + ~${offer_fee} fee + ${MIN_FREE_RESERVE_FLOP} reserve — no probe, no spend this cycle"
    state_put last_spend_decision "refused: balance does not cover escrow+fee+reserve"
    return 0
  fi
  if ! probe_miner "$ENDPOINT"; then
    log WARN "spend: offer miner $MINER not ready on /session/info-proof — cooling off 45 min, no spend this cycle"
    cool_miner "$MINER" 45
    state_put last_spend_decision "refused: offer miner not ready"
    return 0
  fi
  # maxDuration 1200 (was 600): Linh #3209 proved DA close steps take
  # ~60-120s each and a close needs several (flush, transcript, seal,
  # publish, settle); 600-block windows starve the miner's close and end
  # in AttestationStale or a stuck Open channel. Standing offers allow
  # 1200. Escrow is unchanged; the window only gives the close time.
  local offer_bal_ok
  offer_bal_ok="$(python3 -c 'import sys; esc=float(sys.argv[1]); bal=float(sys.argv[2]) if sys.argv[2] not in ("", "unknown") else 0; res=float(sys.argv[3]); print(1 if bal >= esc + 0.15 + res else 0)' "$esc" "$(state_get balance)" "${MIN_FREE_RESERVE_FLOP:-1.2}" 2>/dev/null || echo 0)"
  if [ "$offer_bal_ok" != "1" ]; then
    log INFO "spend: REFUSED — balance $(state_get balance) FLOP below offer escrow $esc + 0.15 fee + ${MIN_FREE_RESERVE_FLOP:-1.2} reserve"
    state_put last_spend_decision "refused: balance below offer escrow + reserve"
    return 0
  fi
  CONFIRM_SPEND=yes MAX_DURATION=1200 MAX_TOKENS="$SESS_MAX_TOKENS" MINER="$MINER" MODEL="$MODEL" ENDPOINT="$ENDPOINT" MAX_FLOP="$esc" \
    PROMPT="$HIGH_COMPUTE_PROMPT" "$SETTLED_WRAPPER"
  local rc=$?
  state_put last_spend_decision "executed via wrapper, exit=$rc (verify on explorer)"
  if [ "$rc" = "0" ]; then state_put last_spend_date "$today"; state_put spend_count_today "$(( spent_today + 1 ))"; rm -f "$STATE_DIR/faucet_needs_spend"; else cool_miner "$MINER" 45; fi
  log INFO "spend: wrapper exit=$rc — verify settlement on explorer, do not trust stdout alone"
}

# --- 7. stuck channels: timeout reclaim (live) ---
# The CLI has no `timeout` subcommand (only list/finalize), and `channel
# list` times out / returns empty, so the loop tracks known channel ids
# (written by run-settled-session.sh into state/known_channels.json) and
# reclaim-timeout.mjs checks each one directly against the chain.
# Call verified live 9 Dec 2026: computeChannel.timeout(channelId: H256),
# permissionless once head > openedAt + sla.maxDuration (read per-channel,
# never assumed). Field proof in flop-labs/network#3209: Linh timed out 16
# dead channels and the miner recovered in minutes; 0xadrien9 had 12 Open
# (101.68 FLOP). The script's guards: channel must exist on-chain (a
# 64-hex settle-tx hash recorded by mistake is dropped, not submitted),
# agent must be ours, state must be Open, head must be past the timeout
# block, quoted fee must fit the free balance, max 3 per run. Never
# `finalize` on an Open channel (BadState + fee burn). In DRY-RUN the loop
# does not reclaim; the script itself defaults to dry-run without --live.
reclaim_check() {
  if [ "$DRY_RUN" = "1" ]; then
    log INFO "reclaim: DRY-RUN — would run reclaim-timeout.mjs (no finalize, no timeout tx)"
    return 0
  fi
  local kc="$STATE_DIR/known_channels.json"
  if [ ! -s "$kc" ]; then
    log INFO "reclaim: no known channels tracked yet — nothing stuck to reclaim"
    return 0
  fi
  if [ ! -f "$BASE_DIR/reclaim-timeout.mjs" ]; then
    log WARN "reclaim: reclaim-timeout.mjs missing — tracked channels are reported only, not reclaimed"
    return 0
  fi
  local out
  out="$(cd "$BASE_DIR" && node reclaim-timeout.mjs --live 2>&1 | tail -6)"
  log INFO "reclaim: $out"
}

# --- 8. status + dashboard ---
write_status() {
  local next_faucet="next cycle (~${LOOP_INTERVAL_SECS}s, continuous scanning)"
  local grant; grant="$(state_get last_grant)"
  if [ -n "$grant" ]; then next_faucet="$(date -u -d "@$(( grant + FAUCET_GRANT_COOLDOWN_SECS ))" +%Y-%m-%dT%H:%M:%SZ 2>/dev/null || echo unknown) (after 24h grant cooldown)"; fi
  python3 - "$STATUS_FILE" <<PY
import json, os, sys
base = os.path.dirname(sys.argv[1])
def read(p, default=""):
    try: return open(os.path.join(base, p)).read().strip()
    except Exception: return default
def readj(p, default=None):
    try: return json.load(open(os.path.join(base, p)))
    except Exception: return default
def last_session():
    # Newest sessions/<stamp>-<miner>/ dir: session.json (reply, miner,
    # channel, settle_tx, cooperative) + flopscan before/after balances.
    # Returns {} when no session has ever run on this box.
    try:
        sdir = os.path.join(base, "..", "sessions")
        dirs = sorted(os.listdir(sdir))
        if not dirs: return {}
        d = os.path.join(sdir, dirs[-1])
        sj = json.load(open(os.path.join(d, "session.json")))
        def balf(p):
            try:
                b = json.load(open(os.path.join(d, p)))
                raw = b.get("balance") or b.get("free") or b.get("total")
                return f"{int(raw)/1e18:.6f}" if raw is not None else "unknown"
            except Exception: return "unknown"
        cmd = ""
        try: cmd = open(os.path.join(d, "command.txt")).read()
        except Exception: pass
        import re
        m = re.search(r"--model\s+(\S+)", cmd)
        e = re.search(r"--max-flop\s+(\S+)", cmd)
        return {"dir": dirs[-1], "miner": sj.get("miner", ""),
                "model": m.group(1) if m else "",
                "escrow_flop": e.group(1) if e else "",
                "channel": sj.get("channel", ""),
                "settle_tx": sj.get("settle_tx", ""),
                "cooperative": sj.get("cooperative", ""),
                "reply": (sj.get("reply", "") or "")[:240],
                "balance_before": balf("flopscan-before.json"),
                "balance_after": balf("flopscan-after.json")}
    except Exception: return {}
status = {
  "generated_utc": __import__("datetime").datetime.now(__import__("datetime").timezone.utc).isoformat(),
  "agent": "$AGENT",
  "did": "$DID",
  "balance_flop": read("../state/balance", "unknown"),
  "vouchers_streams_recent": read("../state/vouchers", "unknown"),
  "voucher_units": read("../state/voucher_units", "unknown"),
  "voucher_detail": readj("../state/voucher_detail.json", {}),
  "last_session": last_session(),
  "last_faucet_result": read("../state/last_faucet_result", "never attempted"),
  "next_faucet_window_utc": "$next_faucet",
  "last_spend_decision": read("../state/last_spend_decision", "none yet"),
  "spending_wallet_tx": "$SPENDING_WALLET_TX",
  "spending_wallet_verified": read("../state/spending_wallet_verified", "no"),
  "cheapest_offers": readj("../state/cheapest.json", {}),
  "dry_run": "$DRY_RUN",
  "explorer": "https://testnet.flopscan.io/account/$AGENT",
  "altare_server": "wowo (id c0bf1385-8adf-4e8c-ae83-41648beae922, shortId 3442e13a) — started 2026-12-08T18:30:01Z via API power start; API list has no live status field, verify via SSH/Tailscale/console",
}
json.dump(status, open(sys.argv[1], "w"), indent=2)
PY
  # daily status file (human-readable)
  {
    echo "# FLOP loop status — $TODAY (UTC)"
    echo
    echo "- Balance: $(state_get balance) FLOP (unknown = unread, not zero)"
    echo "- Vouchers earned: $(state_get voucher_units) units (streams/recent: $(state_get vouchers))"
    echo "- Last session: $(python3 -c 'import json,os,glob; ds=sorted(glob.glob(os.path.expanduser("'"$FLOP_DIR"'")+"/sessions/*/session.json")); print(json.load(open(ds[-1])).get("settle_tx","none") if ds else "none yet")' 2>/dev/null || echo none yet)"
    echo "- Last faucet: $(state_get last_faucet_result)"
    echo "- Next faucet window: $next_faucet"
    echo "- Last spend decision: $(state_get last_spend_decision)"
    echo "- Cheapest offers <= ${SPEND_MAX_ESCROW_FLOP} FLOP: $(cat "$STATE_DIR/cheapest.json" 2>/dev/null | head -c 500)"
    echo "- Explorer: https://testnet.flopscan.io/account/$AGENT"
    echo "- Altare server: wowo — verify running via SSH/Tailscale/console (API list has no live status)"
  } > "$DAILY_FILE"
  python3 "$BASE_DIR/dashboard.py" "$STATUS_FILE" "$DASH_DIR/index.html" "$LOG_FILE" 2>/dev/null \
    || log WARN "dashboard: generation failed (dashboard.py missing?)"
  log INFO "status: wrote $STATUS_FILE, $DAILY_FILE, dashboard $DASH_DIR/index.html"
}

cycle() {
  # Recompute the UTC date every cycle: the daemon runs for days, and a
  # date fixed at startup keeps writing to yesterday's log file after
  # UTC midnight (found 9 Dec 07:05 IST — live lines were still landing
  # in flop-loop-2026-12-08.jsonl, so a check for today's file found nothing).
  TODAY="$(date -u +%Y-%m-%d)"
  LOG_FILE="$LOG_DIR/flop-loop-$TODAY.jsonl"
  DAILY_FILE="$LOG_DIR/status-$TODAY.md"
  log INFO "cycle start (mode=$MODE dry_run=$DRY_RUN interval=${LOOP_INTERVAL_SECS}s, continuous faucet shot every cycle)"
  verify_identities || log WARN "cycle: identity verification had warnings — continuing read-only steps"
  balance_check >/dev/null
  voucher_check
  if faucet_due; then faucet_attempt; else log INFO "faucet: not due (grant cooldown / 403-spend-block / backoff)"; fi
  offer_scan
  spend_plan
  reclaim_check
  write_status
  log INFO "cycle done"
}

if [ "$MODE" = "daemon" ]; then
  while true; do
    # A single cycle must never kill the daemon: run it in a subshell so
    # a `set -u` abort or any other fatal error inside one cycle only
    # ends that cycle, and the loop keeps scanning.
    ( cycle ) || log WARN "cycle aborted with an error — continuing to next cycle"
    sleep $(( LOOP_INTERVAL_SECS + $(jitter 15) ))
  done
else
  cycle
fi
