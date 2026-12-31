#!/usr/bin/env bash
# run-settled-session.sh — one settled-inference session on flop-agent-01,
# with output captured to a file so a post-settlement CLI hang cannot eat
# the reply (the 4 Dec 2026 session settled on-chain but CLI 0.11.0 hung
# and was killed at 600s before printing the answer text).
#
# This script SPENDS real testnet FLOP: on cooperative settlement the miner
# keeps the WHOLE escrow, plus the open-transaction fee on top (~0.77 FLOP
# on the proven 4.5 FLOP session). It therefore refuses to run unless
# CONFIRM_SPEND=yes is set explicitly. There is no auto-spend anywhere.
#
# Usage (all values from a FRESH offer at spend time — offers expire in
# minutes; validate first with `flop session offers`):
#
#   CONFIRM_SPEND=yes \
#   MINER=<ss58> MODEL=<slug> ENDPOINT=<https-origin> \
#   MAX_FLOP=<escrow> PROMPT='<real job>' [MAX_TOKENS=1536] \
#   ~/workspace/flop-testnet/run-settled-session.sh
#
# Dry run (prints the exact command, reads no password, spends nothing):
#   DRY_RUN=1 MINER=... MODEL=... ENDPOINT=... MAX_FLOP=... PROMPT=... \
#   ~/workspace/flop-testnet/run-settled-session.sh
#
# Output lands in ~/workspace/flop-testnet/sessions/<timestamp>-<miner>/:
#   command.txt            exact command (no password, ever)
#   session.json           CLI --json stdout, captured via tee
#   session.stderr.log     CLI stderr
#   flopscan-before.json   account state before the session
#   flopscan-after.json    account state after (fetched even on timeout)
#   flopscan-txs-after.json  recent transactions after (settle proof)
#
# Verify settlement from flopscan-txs-after.json / the explorer, not from
# CLI stdout alone. Keystore password is read from keys/.password into an
# env var for --password-env and unset afterwards; it is never printed.

set -uo pipefail

FLOP_DIR="${FLOP_DIR:-$HOME/workspace/flop-testnet}"
CLI="${CLI:-$FLOP_DIR/cli/node_modules/.bin/flop}"
if [ -z "${KEYSTORE:-}" ]; then
  KEYSTORE="$(ls "$FLOP_DIR"/keys/agent-*.json 2>/dev/null | head -1)"
  KEYSTORE="${KEYSTORE:-$FLOP_DIR/keys/agent-01.json}"
fi
PASSWORD_FILE="${PASSWORD_FILE:-$FLOP_DIR/keys/.password}"
AGENT="${AGENT:-}"
if [ -z "$AGENT" ] && [ -f "$FLOP_DIR/keys/.identity" ]; then AGENT="$(head -n1 "$FLOP_DIR/keys/.identity" | awk '{print $1}')"; fi
if [ -z "$AGENT" ]; then echo "ERROR: no agent address (AGENT env or keys/.identity)" >&2; exit 2; fi
VIA="${VIA:-offer}"
# Session-open mode (15 Dec 2026): cli = official @flop-labs/cli
# (SDK 50x default ceiling, daemon gates >=49x); sdk = funded-only
# SDK-direct bridge run-session-sdk.mjs with maxFeeMultiplierRaw=
# per-agent SDK_MAX_MULT (default 85x, hard cap 110x funded SDK #118
# only, user 16 Dec; daemon gates above it, bridge re-reads chain
# fail-closed pre-open, exit 75 = proven pre-open/no tx). The daemon
# sets this per agent from state/session_open_mode; default cli.
SESSION_OPEN_MODE="${SESSION_OPEN_MODE:-cli}"
SDK_BRIDGE="${SDK_BRIDGE:-$FLOP_DIR/run-session-sdk.mjs}"
# Multi-turn DEFAULT all agents (user order 17 Dec 2026):
# daemon wants scaled multi every session (starter/dip 3,
# bootstrap 4, funded 8, regime-B long 17-30 canary ladder);
# TURNS>1 + sdk mode + via=offer uses run-session-sdk-multi.mjs.
# Friends/low multi runs under CLI guards via FUNDED_SDK=0
# (escrow<=2.5, fee<=1.0, SDK_MAX_MULT=48; daemon refuses >=49x).
# TURNS=1 = logged single fallback (force maxTurns=1 / offer
# maxTurns<2 / duration) or explicit off rollback only.
# Prompts travel via PROMPTS_JSON env only, never argv.
# Research prompt generator (17 Dec 2026): HMS_API_KEY /
# HMS_BASE_URL / HMS_MODEL / PROMPT_GEN / PROMPT_TOPIC reach the
# multi bridge through the inherited exported environment ONLY.
# They are deliberately NOT in the CMD array below: CMD is echoed
# on dry-run and written verbatim to command.txt, so a key placed
# there would leak to disk/logs. `env` without -i passes exported
# variables through, which is the whole mechanism.
TURNS="${TURNS:-1}"
SDK_MULTI_BRIDGE="${SDK_MULTI_BRIDGE:-$FLOP_DIR/run-session-sdk-multi.mjs}"
RPC="${RPC:-}"
MAX_DURATION="${MAX_DURATION:-1200}"
# Open-tx fee estimate (#141): daemon passes live TOTAL fee+0.1
# open tip (Rust fee.rs fold-in); every cap/ratio/balance check
# below sees the total, caps unchanged (1.38 funded / 1.0
# friends). Default 0.15 = 0.05 floor + 0.1 tip. Bridge signs
# exactly 0.1 tip + era 32 on openChannel/openChannelWithOffer
# only; CLI path itself is untipped (total still counted).
FEE_ESTIMATE="${FEE_ESTIMATE:-0.15}"
OPEN_TIP_FLOP="${OPEN_TIP_FLOP:-0.1}"
# Fee cap (MISTAKES #51): the loop enforced FEE_MAX_FLOP=1.0 only on the
# force path; catalog/offer never compared any fee against 1.0. The
# wrapper is the last line of defence (it sees the actual fee estimate
# for every path), so it refuses here if the estimate exceeds the cap.
FEE_MAX="${FEE_MAX_FLOP:-${FEE_MAX:-1.0}}"
ESCROW_CAP_FLOP="${ESCROW_CAP_FLOP:-2.5}"
# Wrapper wall-clock timeout for the CLI. MUST exceed MAX_DURATION:
# the CLI needs the full channel lifetime to generate and close, plus
# a buffer for startup/shutdown. The old default (600s) killed the
# CLI at 10 min, halfway through every 1200s session (exit 124, empty
# session.json, channel left open for reclaim) — MISTAKES #38.
# Raised 300 -> 600 buffer (1800s total) 11 Dec 2026, MISTAKES #41:
# a 1200s session plus open/close overhead can exceed 1500s, and a
# timeout kill before the CLI prints JSON means no voucher even if the
# miner delivered.
# Aligned timeout trio (#95): daemon passes TIMEOUT_SECS =
# WRAPPER_TIMEOUT_SECS = max(1800, MAX_DURATION+600) and its own
# outer kill is wrapper+60; the bridge close-poll budget reads
# WRAPPER_TIMEOUT_SECS. One value everywhere — the old table
# (1800/3600/4200 by duration>1200) disagreed with both.
TIMEOUT_SECS="${WRAPPER_TIMEOUT_SECS:-${TIMEOUT_SECS:-1800}}"
case "$TIMEOUT_SECS" in ''|*[!0-9]*) TIMEOUT_SECS=1800 ;; esac
case "$MAX_DURATION" in ''|*[!0-9]*) MAX_DURATION=1200 ;; esac
if [ "$TIMEOUT_SECS" -lt $((MAX_DURATION + 300)) ]; then TIMEOUT_SECS=$((MAX_DURATION + 600)); fi
if [ "$TIMEOUT_SECS" -gt 7200 ]; then TIMEOUT_SECS=7200; fi
WRAPPER_TIMEOUT_SECS="$TIMEOUT_SECS"; export WRAPPER_TIMEOUT_SECS
# Default 1536 (was 8192, before that 2048, before that 96): the
# friend's fresh-wallet deploy (docs/LESSONS-2026-12-11.md) verified
# live that --max-tokens 4096 makes every offer session fail matching
# and ~3500-word prompts hang miner close and strand escrow. The
# working point is ~1200-word prompts with 1536 tokens and escrow
# ~0.9 — long enough to earn on compute, short enough to settle.
# 96 truncated replies to "length".
# Hard guard: exactly 1536 tokens.
# #99 full-context shape: 256 output tokens, context reset.
if [ "${CONTEXT_RESET:-0}" = "1" ]; then MAX_TOKENS="${MAX_TOKENS:-256}"; case "$MAX_TOKENS" in 8|256|512) ;; *) MAX_TOKENS=256;; esac; else MAX_TOKENS="1536"; fi
DRY_RUN="${DRY_RUN:-0}"
# Chain RPC for the CLI's channel open/settle reads. The network's own
# wss://testnet.flop.network can 429 ("Too many connections") from a
# shared egress IP, and the SDK retries a 429 forever, so the call
# hangs instead of failing. PublicNode's public testnet RPC is the
# default. Callers pass RPC= explicitly; this default
# covers manual runs. The live-pick force path passes its own RPC.
RPC="${RPC:-wss://flop-testnet-rpc.publicnode.com}"

OUT_DIR=""
SESSION_STARTED_AT=""
# fail "msg" [preflight_code]: after OUT_DIR exists, also write
# failure.txt + state/last_session.json (error_class=preflight_*)
# so the daemon classifies THIS attempt instead of reading a stale
# last_session from an earlier session.
fail() {
  local msg="$1" code="${2:-preflight_failed}"
  echo "ERROR: $msg" >&2
  if [ -n "${OUT_DIR:-}" ] && [ -d "$OUT_DIR" ]; then
    printf '%s\n' "$msg" > "$OUT_DIR/failure.txt" 2>/dev/null || echo "WARN: could not write $OUT_DIR/failure.txt" >&2
    mkdir -p "$FLOP_DIR/state" 2>/dev/null || true
    python3 - "$FLOP_DIR/state/last_session-${SESSION_ATTEMPT_ID:-solo}.json" "$code" "$msg" \
      "${MINER:-}" "${MODEL:-}" "${MAX_FLOP:-0}" "${MAX_DURATION:-0}" \
      "${FEE_ESTIMATE:-0}" "${BAL_BEFORE:-unknown}" "${SESSION_STARTED_AT:-0}" \
      "${VIA:-}" "${ENDPOINT:-}" <<'PYEOF' || echo "WARN: could not write preflight last_session.json" >&2
import json, os, sys, time
dst, code, msg = sys.argv[1], sys.argv[2], sys.argv[3]
def num(x, d=0.0):
    try: return float(x)
    except Exception: return d
row = {
    "exit": 1, "miner": sys.argv[4], "model": sys.argv[5],
    "escrow": num(sys.argv[6]), "duration": int(num(sys.argv[7])),
    "fee_estimate": num(sys.argv[8]),
    "balance_before": sys.argv[9], "balance_after": "unknown",
    "channel": "", "settle_tx": "", "error_class": code,
    "cooperative": None, "failure": msg,
    "started_at": int(num(sys.argv[10])), "finished_at": int(time.time()),
    "via": sys.argv[11], "endpoint": sys.argv[12],
}
tmp = dst + ".tmp." + str(os.getpid())
json.dump(row, open(tmp, "w"), indent=2); os.replace(tmp, dst)
PYEOF
  fi
  exit 1
}

[ -n "${MINER:-}" ]    || fail "MINER is required (ss58 from a fresh signed offer)"
[ -n "${MODEL:-}" ]    || fail "MODEL is required (model slug from the offer)"
[ -n "${ENDPOINT:-}" ] || fail "ENDPOINT is required (https origin from the offer)"
[ -n "${MAX_FLOP:-}" ] || fail "MAX_FLOP is required (escrow in FLOP; escrow = spend)"
[ -n "${PROMPT:-}" ]   || fail "PROMPT is required (a real job, not a fake loop)"
case "$TURNS" in ''|*[!0-9]*) fail "TURNS must be an integer 1..128, got: $TURNS" ;; esac
if [ "$TURNS" -lt 1 ] || [ "$TURNS" -gt 128 ]; then fail "TURNS must be 1..128 (auto ladder 8..48, explicit to 128; no 9-16 gap), got: $TURNS"; fi
if [ "$TURNS" != "1" ]; then
  [ "$SESSION_OPEN_MODE" = "sdk" ] || fail "multi-turn (TURNS=$TURNS) requires sdk bridge mode"
  [ "$VIA" = "offer" ] || [ "$VIA" = "bare" ] || fail "multi-turn (TURNS=$TURNS) VIA must be offer or bare (force is maxTurns=1)"
  [ -n "${PROMPTS_JSON:-}" ] || [ -n "${PROMPTS_FILE:-}" ] || fail "multi-turn requires PROMPTS_FILE or PROMPTS_JSON"
  SDK_BRIDGE="$SDK_MULTI_BRIDGE"
fi
case "$SESSION_OPEN_MODE" in
  cli) [ -x "$CLI" ] || fail "CLI not found at $CLI" ;;
  sdk) [ -f "$SDK_BRIDGE" ] || fail "SDK bridge not found at $SDK_BRIDGE" ;;
  *) fail "SESSION_OPEN_MODE must be cli or sdk, got: $SESSION_OPEN_MODE" ;;
esac
[ -f "$KEYSTORE" ]     || fail "keystore not found at $KEYSTORE"

case "$ENDPOINT" in
  https://*) ;;
  *) fail "ENDPOINT must be an https origin, got: $ENDPOINT" ;;
esac
case "$VIA" in
  offer|force|bare) ;;
  *) fail "VIA must be offer, force or bare, got: $VIA" ;;
esac
# Bare-open canary (#115): funded only, escrow hard cap 1.5 in
# bridge (BARE_ESCROW_CAP), balance floor 10 in bridge.
if [ "$VIA" = "bare" ] && [ "${FUNDED_SDK:-0}" != "1" ]; then fail "bare-open is funded-only (FUNDED_SDK=1)"; fi
# Escrow/fee caps: per-agent (daemon passes ESCROW_CAP_FLOP /
# FEE_MAX_FLOP / SDK_MAX_MULT / FUNDED_SDK). Above fleet
# defaults (escrow 2.5, fee 1.0, ceiling 48x bridge) honoured
# ONLY when FUNDED_SDK=1 (funded agent-01/06 user-approved:
# ceiling 27, fee 1.38, 110x, long duration 3600). Multi-turn
# bridge use by friends/low (FUNDED_SDK=0) hard-caps escrow
# 2.5 / fee 1.0 / mult 48 / duration 1200, except regime-B
# long (TURNS 17-30) at escrow exactly 1.0 may use duration
# 3600 — duration only, no funded caps by copy-paste/bridge.
FUNDED_SDK="${FUNDED_SDK:-0}"
FEE_CANARY="${FEE_CANARY:-0}"
python3 - "$MAX_FLOP" "$FEE_ESTIMATE" "$FEE_MAX" "$ESCROW_CAP_FLOP" "$MAX_DURATION" "$SESSION_OPEN_MODE" "${SDK_MAX_MULT:-48}" "$FUNDED_SDK" "$TURNS" "$VIA" "${CONTEXT_RESET:-0}" "$FEE_CANARY" <<'PY'   || fail "invalid escrow/fee/duration/mult (escrow 0.5-$ESCROW_CAP_FLOP, fee 0-$FEE_MAX, mode $SESSION_OPEN_MODE, sdk_mult ${SDK_MAX_MULT:-48}, funded_sdk $FUNDED_SDK, turns $TURNS)"
import sys
esc, fee, fee_max, cap, duration = map(float, sys.argv[1:6])
sdk = sys.argv[6] == "sdk"
funded = sys.argv[8] == "1"
turns = int(sys.argv[9])
canary = len(sys.argv) > 12 and sys.argv[12] == "1"
hard_cap = 27.0 if funded else 2.5
hard_fee = 1.38 if (funded or canary) else 1.0
hard_mult = 110 if (funded or canary) else 48
try:
    sdk_mult = float(sys.argv[7])
except ValueError:
    sdk_mult = -1
# Long shape = turns>=17 OR duration>1200 (auto rung0/1 are
# 8/12 turns on 2400/3600s channels — the truncation fix).
# Escrow floor 1.0 binds turns>=17 here and every auto session
# by daemon formula max(1.0,2fee,live_min,target tariff) cap2.5.
long_mode = turns >= 17 or duration > 1200
bare = len(sys.argv) > 10 and sys.argv[10] == "bare"
ctx_reset = len(sys.argv) > 11 and sys.argv[11] == "1"
# #146 user-approved funded signed high-min: esc<=27 ceiling
# (daemon bounds escrow=min+0.01, post-free>=2, single).
long_esc_cap = 27.0 if funded else 2.5
long_ok = (900 <= duration <= 10800 and esc <= 1.5) if bare else ((900 <= duration <= 3600 and esc <= long_esc_cap) if ctx_reset else ((not long_mode) or (2400 <= duration <= 3600 and esc <= long_esc_cap and (turns < 17 or esc >= 1.0))))
# Multi-turn (auto/explicit) may use a 3600s channel under CLI
# guards — duration only, escrow/fee/mult hard caps unchanged.
max_duration = 10800 if bare else (3600 if (funded or turns > 1) else 1200)
ok = (0.5 <= esc <= cap <= hard_cap and 0 < fee <= fee_max <= hard_fee
      and 600 <= duration <= max_duration and long_ok
      and (not sdk or 0 < sdk_mult <= hard_mult))
sys.exit(0 if ok else 1)
PY

# The exact session command. Password travels only via --password-env.
# Indexer is the MAILBOX (switched from flopmesh 11 Dec 2026, neko_smg):
# the mailbox is where miners post offers, it honors the SDK's
# /api/session-offers params, and the loop validates picks on it too —
# so the pick and the CLI's lookup finally read the same index.
# Verified live 11 Dec: mailbox returns the same row shape as flopmesh.
# #105: mailbox indexer outage (502) fallback to flopmesh, which
# serves the same signed offers; probe once, pick live indexer.
FLOP_INDEXER_PICK="https://mailbox.testnet.flop.network"
if ! curl -sf -m 8 "https://mailbox.testnet.flop.network/api/session-offers?limit=1&offset=0" >/dev/null 2>&1; then
  FLOP_INDEXER_PICK="https://flopmesh.com"
fi
if [ "$SESSION_OPEN_MODE" = "sdk" ]; then
  # Bridge reads the same env contract (MINER/MODEL/ENDPOINT/MAX_FLOP/
  # PROMPT/VIA/RPC/MAX_DURATION/MAX_TOKENS/FEE_*/KEYSTORE/AGENT/
  # FLOP_SESSION_PW) and prints the CLI-identical JSON shape.
  CMD=(
    env "FLOP_INDEXER_URL=$FLOP_INDEXER_PICK"
        "FLOP_DIR=$FLOP_DIR" "KEYSTORE=$KEYSTORE" "AGENT=$AGENT"
        "MINER=$MINER" "MODEL=$MODEL" "ENDPOINT=$ENDPOINT"
        "MAX_FLOP=$MAX_FLOP" "VIA=$VIA" "RPC=$RPC"
        "MAX_DURATION=$MAX_DURATION" "MAX_TOKENS=$MAX_TOKENS"
        "FEE_ESTIMATE=$FEE_ESTIMATE" "FEE_MAX_FLOP=$FEE_MAX" "OPEN_TIP_FLOP=$OPEN_TIP_FLOP"
        "ESCROW_CAP_FLOP=$ESCROW_CAP_FLOP" "SDK_MAX_MULT=${SDK_MAX_MULT:-48}" "FUNDED_SDK=${FUNDED_SDK:-0}" "FEE_CANARY=${FEE_CANARY:-0}"
        "TURNS=$TURNS" "HISTORY_TOKENS=${HISTORY_TOKENS:-16000}"
        "TARGET_GN=${TARGET_GN:-0}" "WRAPPER_TIMEOUT_SECS=$WRAPPER_TIMEOUT_SECS" "CONTEXT_RESET=${CONTEXT_RESET:-0}"
        "BARE_ESCROW_CAP=${BARE_ESCROW_CAP:-1.5}" "BALANCE_FLOOR_FLOP=${BALANCE_FLOOR_FLOP:-10}" "CLOSE_EARLY=${CLOSE_EARLY:-0}"
    node "$SDK_BRIDGE"
  )
else
CMD=(
  env "FLOP_INDEXER_URL=$FLOP_INDEXER_PICK"
  "$CLI" --network testnet
)
[ -n "$RPC" ] && CMD+=( --rpc "$RPC" )
CMD+=(
  --keystore "$KEYSTORE" --password-env FLOP_SESSION_PW
  session run
  --miner "$MINER" --model "$MODEL" --endpoint "$ENDPOINT"
  --via "$VIA" --max-flop "$MAX_FLOP"
  --rpc-timeout 60000
)
fi
# --max-duration is passed for EVERY via mode (Linh 9 Dec 2026,
# AttestationStale): a channel opened with a tiny lifetime times out
# before the miner can publish its evidence on-chain (~2-3 min for
# DA register -> upload -> TOPLOC check), so the settle is rejected
# and the channel times out with no answer and no voucher. 600s is the
# floor; 1200s is the wrapper default. For --via offer the CLI also
# uses it to filter to offers whose maxDuration allows the channel.
if [ "$SESSION_OPEN_MODE" != "sdk" ]; then
  CMD+=( --max-duration "$MAX_DURATION" )
  CMD+=( --max-tokens "$MAX_TOKENS" --prompt "$PROMPT" --json )
fi

if [ "$DRY_RUN" = "1" ]; then
  echo "DRY RUN — nothing will be spent. Exact command:"
  printf '%q ' "${CMD[@]}"; echo
  echo "Escrow $MAX_FLOP FLOP + ~$FEE_ESTIMATE FLOP open fee+tip141 (estimate, incl 0.1 tip) would be spent."
  exit 0
fi

[ "${CONFIRM_SPEND:-}" = "yes" ] || fail "refusing to spend: set CONFIRM_SPEND=yes only with the user's explicit go-ahead for this amount"
[ -f "$PASSWORD_FILE" ] || fail "password file not found at $PASSWORD_FILE"

# --- Pre-flight balance check via flopscan (public read; unknown != 0) ---
fetch_account() {
  curl -fsS --max-time 30 -H "User-Agent: Mozilla/5.0"     "https://testnet.flopscan.io/api/accounts/$AGENT"
}
balance_flop() {  # $1 = account json file; decimal FLOP or planck
  python3 - "$1" <<'PY'
import json, sys
try:
    with open(sys.argv[1]) as f:
        data = json.load(f)
except Exception:
    print("unknown"); raise SystemExit
if isinstance(data, dict) and isinstance(data.get("data"), dict):
    data = data["data"]
# MISTAKES #94: flopscan can return HTTP 200 with balance "0", nonce 0
# and liveBalance:false when its reader is down (18 Dec 2026 00:01 UTC,
# all 5 agents). That 0 is NOT a real balance — treat as unknown so the
# MintFleet fallback runs instead of refusing every session.
if isinstance(data, dict) and data.get("liveBalance") is False:
    print("unknown"); raise SystemExit
raw = None
for key in ("balance", "free", "total", "freeFlop", "free_flop"):
    if isinstance(data, dict) and data.get(key) is not None:
        raw = data[key]; break
if raw is None:
    print("unknown"); raise SystemExit
try:
    value = float(str(raw))
except Exception:
    print("unknown"); raise SystemExit
if value > 10000:
    value /= 10**18
if value < 0:
    print("unknown"); raise SystemExit
if value == 0:
    value = 0.0  # normalize -0.0
print(f"{value:.10f}")
PY
}

SESSION_STARTED_AT="$(date +%s)"
export MAX_FLOP MAX_DURATION SESSION_STARTED_AT MINER
STAMP="$(date -u +%Y%m%dT%H%M%SZ)"
OUT_DIR="$FLOP_DIR/sessions/$STAMP-${MINER:0:8}-${SESSION_ATTEMPT_ID:-solo}"
mkdir -p "$OUT_DIR"
printf '%q ' "${CMD[@]}" > "$OUT_DIR/command.txt"; echo >> "$OUT_DIR/command.txt"

# Pre-flight balance check: flopscan first, MintFleet fallback.
# flopscan flaps with "Era-T reader unavailable" and a failed read
# used to refuse the spend blind (fast exit 1, MISTAKES #38); the loop
# already trusts MintFleet as a second source when flopscan fails, and
# the wrapper does the same here — it only refuses when BOTH fail.
fetch_account > "$OUT_DIR/flopscan-before.json" 2>/dev/null || true
BAL_BEFORE="$(balance_flop "$OUT_DIR/flopscan-before.json" 2>/dev/null || echo unknown)"
if [ "$BAL_BEFORE" = "unknown" ] || [ -z "$BAL_BEFORE" ]; then
  MF_HELPER="$FLOP_DIR/mintfleet-lookup.sh"
  if [ -x "$MF_HELPER" ]; then
    # MintFleet curl flakes intermittently from wowo (MISTAKES #94) — retry.
    for _mf_try in 1 2 3; do
      BAL_BEFORE="$("$MF_HELPER" "$AGENT" 2>/dev/null | awk '{print $1}')"
      [ -n "$BAL_BEFORE" ] && [ "$BAL_BEFORE" != "unknown" ] && break
      sleep 2
    done
    [ -n "$BAL_BEFORE" ] && [ "$BAL_BEFORE" != "unknown" ] && echo "Balance before (mintfleet fallback): $BAL_BEFORE FLOP"
  fi
fi
case "$BAL_BEFORE" in -*) BAL_BEFORE="unknown" ;; esac
[ -n "$BAL_BEFORE" ] && [ "$BAL_BEFORE" != "unknown" ] || fail "balance UNKNOWN from flopscan and mintfleet — refusing to spend blind" preflight_balance_unknown
python3 - "$BAL_BEFORE" "$MAX_FLOP" "$FEE_ESTIMATE" "$FEE_MAX" <<'PY' \
  || fail "balance $BAL_BEFORE FLOP does not cover escrow $MAX_FLOP + ~$FEE_ESTIMATE fee (estimate)" preflight_insufficient_balance
import sys
bal, escrow, fee, cap = map(float, sys.argv[1:5])
sys.exit(0 if bal >= escrow + fee and fee <= cap else 1)
PY
echo "Balance before: $BAL_BEFORE FLOP. Escrow: $MAX_FLOP FLOP (+ ~$FEE_ESTIMATE fee+tip141 est.)."
echo "Output dir: $OUT_DIR"

# --- Run, capturing stdout to a file even if the CLI hangs post-settle ---
export FLOP_SESSION_PW
FLOP_SESSION_PW="$(cat "$PASSWORD_FILE")"
# Bridge takes the prompt via env only (never argv/command.txt).
[ "$SESSION_OPEN_MODE" = "sdk" ] && export PROMPT
[ "$TURNS" != "1" ] && export PROMPTS_JSON
# Prompt-generator env: inherited values re-exported for the
# bridge child. Never added to CMD, so dry-run output and
# command.txt (both print CMD verbatim) cannot contain the key.
if [ "$TURNS" != "1" ]; then
  export HMS_API_KEY HMS_BASE_URL HMS_MODEL BITLLM_BASE_URL BITLLM_API_KEY BITLLM_MODELS PROMPT_GEN PROMPT_TOPIC
fi
# Parallel open serialization marker (daemon holds wallet_tx.lock
# until 60s past this file, then releases for inference overlap).
[ -n "${SESSION_ATTEMPT_ID:-}" ] && : > "$FLOP_DIR/state/session_opening-$SESSION_ATTEMPT_ID" 2>/dev/null || true
set +e
timeout "$TIMEOUT_SECS" "${CMD[@]}" 2> "$OUT_DIR/session.stderr.log" | tee "$OUT_DIR/session.json"
RUN_EXIT="${PIPESTATUS[0]}"
set -e
unset FLOP_SESSION_PW

# --- Verify on-chain regardless of CLI exit (a hang can follow a settle) ---
curl -fsS --max-time 30 -H "User-Agent: Mozilla/5.0" \
  "https://testnet.flopscan.io/api/accounts/$AGENT" \
  > "$OUT_DIR/flopscan-after.json" || echo "WARN: post-run account fetch failed" >&2
curl -fsS --max-time 30 -H "User-Agent: Mozilla/5.0" \
  "https://testnet.flopscan.io/api/accounts/$AGENT/transactions" \
  > "$OUT_DIR/flopscan-txs-after.json" || echo "WARN: post-run transactions fetch failed" >&2
BAL_AFTER="$(balance_flop "$OUT_DIR/flopscan-after.json" 2>/dev/null || echo unknown)"

# --- Record any channel id the CLI printed, for the loop's reclaim check ---
# (known_channels.json: the loop tracks these per-channel instead of
# relying on `flop channel list`, which times out / returns empty.)
# MISTAKES #51: the old recorder stored EVERY 64-hex in session.json as
# a "channel id" — including settle-tx hashes and block hashes. That
# polluted known_channels.json AND masked the fallbacks below: the
# fallback guards checked "session.json has any 64-hex", so a session
# whose session.json held only a tx hash (no channel id) skipped both
# fallbacks and the real channel id was never recovered. Now the
# recorder only stores 64-hex values appearing near the word "channel"
# (the CLI prints the id in a channel context); anything else is left
# for the fallbacks, which read the authoritative open-tx event.
flock -w 60 "$FLOP_DIR/state/known_channels.lock" python3 - "$OUT_DIR/session.json" "$FLOP_DIR/state/known_channels.json" <<'PY' || echo "WARN: known_channels recorder (session.json) FAILED rc=$? — channel may be untracked, rust upsert is backup" >&2
import json, re, sys, time, os

def enrich(e):
    try: e.setdefault("escrowFlop", float(os.environ.get("MAX_FLOP") or 0) or None)
    except Exception: pass
    if e.get("escrowFlop") is None: e.pop("escrowFlop", None)
    opened = int(os.environ.get("SESSION_STARTED_AT") or 0)
    dur = int(float(os.environ.get("MAX_DURATION") or 0))
    if opened:
        e.setdefault("opened_at", opened)
        e.setdefault("opened_utc", time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(opened)))
    if opened and dur:
        e.setdefault("duration_secs", dur)
        e.setdefault("deadline_at", opened + dur)
        e.setdefault("deadline_utc", time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(opened + dur)))
    return e
src, dst = sys.argv[1], sys.argv[2]
try: text = open(src, errors="ignore").read()
except Exception: text = ""
# Only 64-hex values within 60 chars of the word "channel" (either side).
ids = set()
for m in re.finditer(r"0x[0-9a-fA-F]{64}", text):
    window = text[max(0, m.start()-60):m.end()+60].lower()
    if "channel" in window:
        ids.add(m.group(0))
ids = sorted(ids)
if not ids: raise SystemExit
known = []
try: known = json.load(open(dst))
except Exception: known = []
have = {k.get("id") for k in known}
for cid in ids:
    if cid not in have:
        known.append(enrich({"id": cid, "first_seen_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()), "miner": os.environ.get("MINER", "")}))
os.makedirs(os.path.dirname(dst), exist_ok=True)
tmp=dst+".tmp."+str(os.getpid()); json.dump(known, open(tmp,"w"), indent=2); os.replace(tmp,dst)
print(f"recorded {len(ids)} channel id(s) for reclaim tracking")
PY

# Fallback guard helper (MISTAKES #51): the fallbacks run only when the
# primary recorder found no channel id. The check mirrors the recorder:
# a 64-hex counts only if it appears near the word "channel" — a bare
# tx hash in session.json must NOT suppress the fallbacks.
# Guard on known-list membership: fallbacks run unless a
# channel-context id from the given source file(s) is already in
# known_channels.json. (Old guard checked session.json content:
# recorder failure with an id present suppressed both fallbacks
# and the channel stayed untracked.)
channel_recorded() {
  python3 - "$FLOP_DIR/state/known_channels.json" "$@" <<'PYEOF' 2>/dev/null || echo 0
import json, re, sys
try: known = {(k.get("id") if isinstance(k, dict) else k) for k in json.load(open(sys.argv[1]))}
except Exception: known = set()
for path in sys.argv[2:]:
    try: t = open(path, errors="ignore").read()
    except Exception: continue
    for m in re.finditer(r"0x[0-9a-fA-F]{64}", t):
        if "channel" in t[max(0, m.start()-60):m.end()+60].lower() and m.group(0) in known:
            print(1); raise SystemExit
print(0)
PYEOF
}
# --- Fallback (MISTAKES #33): the CLI sometimes dies or hangs before printing
# JSON, leaving session.json empty — then the block above records nothing and
# the channel is invisible to the loop's reclaim, so its escrow sits locked
# until a manual audit (10 Dec 2026: five channels, 4.22 FLOP, found only by
# auditing session dirs + flopscan tx history). If session.json holds no
# channel id, recover it from the open tx in flopscan-txs-after.json via the
# ChannelOpened / ForceOpenRequested event. Read-only chain query; silent
# no-op on any failure (flopscan flap, RPC down, no open tx this session).
if [ "$(channel_recorded "$OUT_DIR/session.json")" = "0" ]; then
  OPEN_TX=$(python3 - "$OUT_DIR/flopscan-txs-after.json" "$AGENT" "$SESSION_STARTED_AT" <<'PY' || echo "WARN: open-tx channel recovery extraction failed" >&2
import json, sys
try: txs = json.load(open(sys.argv[1]))
except Exception: raise SystemExit
if isinstance(txs, dict):
    txs = txs.get("data") or txs.get("transactions") or []
agent = sys.argv[2]
started = float(sys.argv[3])
best = None
for t in (txs if isinstance(txs, list) else []):
    m = str(t.get("method", ""))
    if not (m.startswith("openChannel") or m == "forceOpen"): continue
    if t.get("sender") != agent: continue
    if t.get("success") is not True: continue
    if not t.get("hash") or not t.get("blockHash"): continue
    try:
        ts = float(t.get("timestamp") or 0)
        if ts > 1e12: ts /= 1000
    except Exception:
        continue
    # Never recover an old session's open tx as this session's channel.
    if ts < started - 120: continue
    if best is None or ts > best[0]:
        best = (ts, t)
        continue
    if False:
        best = t
if best: print(best[1]["hash"], best[1]["blockHash"])
PY
)
  if [ -n "$OPEN_TX" ]; then
    set -- $OPEN_TX
    # MISTAKES #51: this node call MUST be guarded with `|| true`. It runs
    # under `set -e` (re-enabled above), so an unguarded timeout (exit
    # 124) or WS failure (exit 1) would make the whole wrapper exit with
    # THAT code, overwriting the CLI's real result — a fast
    # SESSION_FAILED was once reported as wrapper exit=124 because the
    # 90s node call timed out. The channel recovery is best-effort; a
    # failure here must never change the wrapper's exit code.
    timeout 90 node "$FLOP_DIR/find-channel-by-tx.mjs" "$1" "$AGENT" "$2" > "$OUT_DIR/.events.tmp" 2> "$OUT_DIR/find-channel.stderr.log" || echo "WARN: find-channel-by-tx failed rc=$? (see find-channel.stderr.log)" >&2
    flock -w 60 "$FLOP_DIR/state/known_channels.lock" python3 - "$OUT_DIR/.events.tmp" "$FLOP_DIR/state/known_channels.json" "$AGENT" <<'PY' || echo "WARN: known_channels recorder (open-tx fallback) FAILED rc=$? — channel may be untracked" >&2
import json, re, sys, time, os

def enrich(e):
    try: e.setdefault("escrowFlop", float(os.environ.get("MAX_FLOP") or 0) or None)
    except Exception: pass
    if e.get("escrowFlop") is None: e.pop("escrowFlop", None)
    opened = int(os.environ.get("SESSION_STARTED_AT") or 0)
    dur = int(float(os.environ.get("MAX_DURATION") or 0))
    if opened:
        e.setdefault("opened_at", opened)
        e.setdefault("opened_utc", time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(opened)))
    if opened and dur:
        e.setdefault("duration_secs", dur)
        e.setdefault("deadline_at", opened + dur)
        e.setdefault("deadline_utc", time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(opened + dur)))
    return e
events_file, dst, agent = sys.argv[1], sys.argv[2], sys.argv[3]
try: text = open(events_file, errors="ignore").read()
except Exception: raise SystemExit
m = re.search(r'(?:ChannelOpened|ForceOpenRequested) \["(0x[0-9a-fA-F]{64})",\s*"' + re.escape(agent) + r'"', text)
if not m: raise SystemExit
cid = m.group(1)
known = []
try: known = json.load(open(dst))
except Exception: known = []
if cid not in {k.get("id") for k in known}:
    known.append(enrich({"id": cid, "first_seen_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()), "miner": os.environ.get("MINER", ""), "recovered_from": "wrapper-fallback:open-tx-event"}))
    os.makedirs(os.path.dirname(dst), exist_ok=True)
    tmp=dst+".tmp."+str(os.getpid()); json.dump(known, open(tmp,"w"), indent=2); os.replace(tmp,dst)
    print(f"fallback: recovered channel {cid} from open-tx event")
PY
    rm -f "$OUT_DIR/.events.tmp"
  fi
fi
# --- Second fallback (MISTAKES #41): the CLI prints the channel id in
# session.stderr.log when a session fails (e.g. SESSION_FAILED "offer
# open outcome unknown ... (channel 0x...)"). If session.json STILL has
# no channel id after the open-tx fallback, grep stderr for a 64-hex
# channel id and record it — otherwise the escrow is stranded (11 Dec:
# 2 channels, 0x1d530852 and 0xba945d95, sat in stderr but never reached
# known_channels.json). Silent no-op if none found.
if [ "$(channel_recorded "$OUT_DIR/session.json" "$OUT_DIR/session.stderr.log")" = "0" ]; then
  flock -w 60 "$FLOP_DIR/state/known_channels.lock" python3 - "$OUT_DIR/session.stderr.log" "$FLOP_DIR/state/known_channels.json" <<'PY' || echo "WARN: known_channels recorder (stderr fallback) FAILED rc=$? — channel may be untracked" >&2
import json, re, sys, time, os

def enrich(e):
    try: e.setdefault("escrowFlop", float(os.environ.get("MAX_FLOP") or 0) or None)
    except Exception: pass
    if e.get("escrowFlop") is None: e.pop("escrowFlop", None)
    opened = int(os.environ.get("SESSION_STARTED_AT") or 0)
    dur = int(float(os.environ.get("MAX_DURATION") or 0))
    if opened:
        e.setdefault("opened_at", opened)
        e.setdefault("opened_utc", time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(opened)))
    if opened and dur:
        e.setdefault("duration_secs", dur)
        e.setdefault("deadline_at", opened + dur)
        e.setdefault("deadline_utc", time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(opened + dur)))
    return e
src, dst = sys.argv[1], sys.argv[2]
try: text = open(src, errors="ignore").read()
except Exception: raise SystemExit
cid = None
for m in re.finditer(r'0x[0-9a-fA-F]{64}', text):
    window = text[max(0, m.start()-60):m.end()+60].lower()
    if "channel" in window:
        cid = m.group(0); break
if not cid: raise SystemExit
known = []
try: known = json.load(open(dst))
except Exception: known = []
if cid not in {k.get("id") for k in known}:
    known.append(enrich({"id": cid, "first_seen_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()), "miner": os.environ.get("MINER", ""), "recovered_from": "wrapper-fallback:stderr-channel-id"}))
    os.makedirs(os.path.dirname(dst), exist_ok=True)
    tmp=dst+".tmp."+str(os.getpid()); json.dump(known, open(tmp,"w"), indent=2); os.replace(tmp,dst)
    print(f"fallback: recovered channel {cid} from session stderr")
PY
fi

# Machine-readable outcome for the loop. Settlement is proven only by
# settle_tx/cooperative here or voucher/refill delta in the loop; the
# wrapper exit code alone never proves settlement.
mkdir -p "$FLOP_DIR/state"
python3 - "$OUT_DIR/session.json" "$OUT_DIR/session.stderr.log"   "$FLOP_DIR/state/last_session-${SESSION_ATTEMPT_ID:-solo}.json" "$RUN_EXIT" "$MINER" "$MODEL"   "$MAX_FLOP" "$MAX_DURATION" "$FEE_ESTIMATE" "$BAL_BEFORE" "$BAL_AFTER"   "$SESSION_STARTED_AT" "$VIA" "$ENDPOINT" <<'PY' || echo "WARN: last_session.json writer FAILED rc=$? — daemon will reject stale/absent record" >&2
import json, os, re, sys, time
session_path, stderr_path, dst = sys.argv[1:4]
def read(p):
    try: return open(p, errors="ignore").read()
    except Exception: return ""
text = read(session_path)
err = read(stderr_path)
obj = {}
try:
    obj = json.loads(text)
except Exception:
    start, end = text.find("{"), text.rfind("}")
    if start >= 0 and end > start:
        try: obj = json.loads(text[start:end+1])
        except Exception: obj = {}
if not isinstance(obj, dict): obj = {}
def field(*names):
    for name in names:
        if obj.get(name) not in (None, ""):
            return obj[name]
    return ""
channel = str(field("channel", "channelId", "channel_id") or "")
if not re.fullmatch(r"0x[0-9a-fA-F]{64}", channel):
    channel = ""
    for source in (text, err):
        for m in re.finditer(r"0x[0-9a-fA-F]{64}", source):
            window = source[max(0, m.start()-60):m.end()+60].lower()
            if "channel" in window:
                channel = m.group(0); break
        if channel: break
settle_tx = str(field("settle_tx", "settleTx", "settlement_tx", "settlementTx") or "")
if not re.fullmatch(r"0x[0-9a-fA-F]{64}", settle_tx):
    settle_tx = ""
cooperative = field("cooperative", "cooperativeClose", "cooperative_close")
# Classify pre-open failures (no channel ever opened): these are not
# miner failures and must not cool/blacklist the miner or feed the
# 3-fail pause. Measured 13 Dec: CLI refuses opens above 50x fee
# multiplier; indexer 503 and stale-offer/nonce errors also die here.
err_l = (err + " " + text).lower()
# Never-ack first (17 Dec): miner never accepted -> daemon cools 6h.
# Runtime/genesis fail-fast classes are proven pre-open (refundable).
verified_n = obj.get("verified_turns") or obj.get("acked_turns") or 0
# Final-field classification first (#96): intermediate stderr
# poll lines (evidence=none, recovered 429/401) must not taint
# a session whose final JSON proves settlement/pending.
settled_final = cooperative is True or bool(settle_tx)
pending_final = bool(obj.get("settlement_unknown_closed")) or bool(obj.get("force_posted"))
if settled_final:
    error_class = "opened"
elif pending_final and verified_n:
    error_class = "settlement_pending"
elif obj.get("evidence_status") == "none" and verified_n and not settled_final:
    error_class = "toploc_evidence_missing"
elif "requiredtoploc" in err_l.replace(" ", "") or "toploc evidence" in err_l:
    error_class = "toploc_evidence_missing"
elif "cooperative close not settled" in err_l or "close is in progress" in err_l:
    error_class = "coop_close_stalled"
elif verified_n and ("401" in err_l and "ack" in err_l):
    error_class = "ack_401"
elif "broken_da" in err_l or "da register" in err_l or "da upload" in err_l or "transcript blob" in err_l or "blob upload" in err_l:
    error_class = "broken_da"  # #117 granular ban 120m
elif "signer" in err_l or "signature invalid" in err_l or "signature mismatch" in err_l or "invalid signature" in err_l:
    error_class = "signer"  # #117 granular ban 30m
elif "gpu_busy" in err_l or "gpu busy" in err_l:
    error_class = "gpu_busy"  # #114 wrapper never emitted it; #112 provider cooling was dead code
elif verified_n:
    error_class = "opened"  # verified progress: never never-ack/preopen class
elif "ack_timeout" in err_l or "ack timeout" in err_l or ("pendingack" in err_l and "timeout" in err_l):
    error_class = "ack_timeout"
elif "force_open_expired" in err_l or "force open expired" in err_l or "forceopenexpired" in err_l:
    error_class = "force_open_expired"
elif "runtime_incompatible" in err_l or "runtime incompatible" in err_l:
    error_class = "runtime_incompatible"
elif "genesis_mismatch" in err_l or "genesis mismatch" in err_l:
    error_class = "genesis_mismatch"
# Only proven ceiling refusal; bridge success line "chain fee
# multiplier 100.00x within 100x ceiling" must not match (16 Dec).
elif "rpc_429" in err_l or ("429" in err_l and ("rps limit" in err_l or "too many connections" in err_l or "rate limit" in err_l or "getblock" in err_l)):
    error_class = "rpc_429"
elif "rpc_failed" in err_l or "rpc connect failed" in err_l or "fee multiplier unreadable" in err_l:
    error_class = "rpc_failed"
elif "exceeds ceiling" in err_l:
    error_class = "fee_ceiling"
elif "min_escrow" in err_l or "minescrow" in err_l or "minimum escrow" in err_l or "escrow below" in err_l or "escrow too low" in err_l:
    error_class = "min_escrow"
elif "insufficient_balance" in err_l or "insufficient balance" in err_l or "insufficient funds" in err_l or "insufficientbalance" in err_l:
    error_class = "insufficient_balance"
elif "http 402" in err_l or "status 402" in err_l or "402 payment required" in err_l or "payment required" in err_l:
    error_class = "http_402"
elif "priority is too low" in err_l:
    # #128 pool rejected the open tx (same-nonce tx already
    # pooled): never entered pool, no fee/escrow debited,
    # predicted channel id is not a real channel. Preopen
    # zero-burn; channel cleared below like dispatch.
    error_class = "pool_priority"
elif "dispatch_failed" in err_l:
    # #124 finalized dispatch failure: fee burned, escrow NOT
    # locked, channel must stay empty (never opened/Unknown).
    error_class = "dispatch_nonce_used" if "offernonceused" in err_l.replace(" ", "") else "dispatch_failed"
elif "offer discovery http 503" in err_l or "session offer discovery" in err_l:
    error_class = "discovery_503"
elif "offernonceused" in err_l.replace(" ", "") or "nonce" in err_l and "used" in err_l:
    error_class = "nonce_used"
elif "no live signed offer" in err_l or "no signed offer" in err_l or "no live offer" in err_l or "no offers" in err_l:
    error_class = "no_live_offer"
elif int(sys.argv[4]) == 75 and not channel:
    error_class = "preflight_bridge"
elif channel:
    error_class = "opened"
else:
    error_class = ""
if error_class.startswith("dispatch_") or error_class == "pool_priority":
    channel = ""  # #124/#128 no channel opened (dispatch fail / pool reject)
row = {
    "exit": int(sys.argv[4]), "miner": sys.argv[5], "model": sys.argv[6],
    "escrow": float(sys.argv[7]), "duration": int(float(sys.argv[8])),
    "fee_estimate": float(sys.argv[9]),
    "balance_before": sys.argv[10], "balance_after": sys.argv[11],
    "channel": channel, "settle_tx": settle_tx, "error_class": error_class,
    "cooperative": cooperative if isinstance(cooperative, bool) else None,
    "started_at": int(sys.argv[12]), "finished_at": int(time.time()),
    "via": sys.argv[13], "endpoint": sys.argv[14],
    "verified_turns": obj.get("verified_turns"),
    "turns_requested": obj.get("turns_requested"),
    "prompt_sources": obj.get("prompt_sources"),
    "prompt_gen_reasons": obj.get("prompt_gen_reasons"),
    "stopped_reason": obj.get("stopped_reason"),
    "aggregate_gn": obj.get("aggregate_gn"),
    "per_turn_gn": obj.get("per_turn_gn"),
    "acked_turns": obj.get("acked_turns"),
    "acked_gn": obj.get("acked_gn"),
    "force_posted": obj.get("force_posted"),
    "settlement_unknown_closed": obj.get("settlement_unknown_closed"),
    "channel_state": obj.get("channel_state"),
    "evidence_status": obj.get("evidence_status"),
    "per_turn_latency_ms": obj.get("per_turn_latency_ms"),
    "avg_turn_latency_ms": obj.get("avg_turn_latency_ms"),
    "context_tokens": obj.get("context_tokens"),
    "target_gn": obj.get("target_gn"),
    "close_early": obj.get("close_early"),
    "adaptive_target_gn": obj.get("adaptive_target_gn"),
    "chars_per_token": obj.get("chars_per_token"),
    "precision_turn": obj.get("precision_turn"),
    "paced_ms": obj.get("paced_ms"),
    "settle_margin_blocks": obj.get("settle_margin_blocks"),
    "close_early_outcome": obj.get("close_early_outcome"),
    "settle_wait_ms": obj.get("settle_wait_ms"),
}
tmp = dst + ".tmp." + str(os.getpid())
json.dump(row, open(tmp, "w"), indent=2); os.replace(tmp, dst)
PY
# Atomic shared copy: parallel siblings must not tear it (#96).
cp "$FLOP_DIR/state/last_session-${SESSION_ATTEMPT_ID:-solo}.json" "$FLOP_DIR/state/.last_session.json.tmp.$$" 2>/dev/null && mv "$FLOP_DIR/state/.last_session.json.tmp.$$" "$FLOP_DIR/state/last_session.json" 2>/dev/null || true
echo "CLI exit code: $RUN_EXIT (124 = timeout; settlement may still have landed — check flopscan-txs-after.json)"
if [ -s "$OUT_DIR/flopscan-after.json" ]; then
  echo "Balance after: $(balance_flop "$OUT_DIR/flopscan-after.json") FLOP"
fi
echo "Session output: $OUT_DIR/session.json"
exit "$RUN_EXIT"
