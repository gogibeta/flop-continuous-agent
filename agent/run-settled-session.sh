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
#   MAX_FLOP=<escrow> PROMPT='<real job>' [MAX_TOKENS=2048] \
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
KEYSTORE="${KEYSTORE:-$FLOP_DIR/keys/agent-01.json}"
PASSWORD_FILE="${PASSWORD_FILE:-$FLOP_DIR/keys/.password}"
AGENT="YOUR_WALLET_ADDRESS"
VIA="${VIA:-offer}"
RPC="${RPC:-}"
MAX_DURATION="${MAX_DURATION:-1200}"
# Open-tx fee: ~0.77 FLOP observed on the 4.5 FLOP offer session 4 Dec;
# live-pick force sessions quote ~0.05 FLOP. Default depends on VIA
# unless FEE_ESTIMATE was explicitly set in the environment.
if [ -z "${FEE_ESTIMATE+x}" ]; then
  if [ "$VIA" = "force" ]; then FEE_ESTIMATE="0.10"; else FEE_ESTIMATE="0.15"; fi # post-8-Dec fee cap: open fee ~0.05, 0.15 is headroom (was 0.77 pre-fix)
fi
TIMEOUT_SECS="${TIMEOUT_SECS:-600}"
# Default 2048 (was 96): the loop's long prompt-pool jobs need the full
# window; 96 truncated replies to "length". Synced from the box 10 Dec 2026
# (box had been running 2048 since an unsynced 12:11 IST edit that day).
MAX_TOKENS="${MAX_TOKENS:-1536}"
DRY_RUN="${DRY_RUN:-0}"
# Chain RPC for the CLI's channel open/settle reads. The network's own
# wss://testnet.flop.network 429s ("Too many connections") from wowo's
# shared Altare egress IP 23.109.214.191 — verified 10 Dec 2026, and the
# SDK retries a 429 forever, so the call hangs instead of failing.
# PublicNode's public testnet RPC works from wowo (WS open 0.11s,
# 27 peers). Callers (flop-loop.sh) pass RPC= explicitly; this default
# covers manual runs. The live-pick force path passes its own RPC.
RPC="${RPC:-wss://flop-testnet-rpc.publicnode.com}"

fail() { echo "ERROR: $*" >&2; exit 1; }

[ -n "${MINER:-}" ]    || fail "MINER is required (ss58 from a fresh signed offer)"
[ -n "${MODEL:-}" ]    || fail "MODEL is required (model slug from the offer)"
[ -n "${ENDPOINT:-}" ] || fail "ENDPOINT is required (https origin from the offer)"
[ -n "${MAX_FLOP:-}" ] || fail "MAX_FLOP is required (escrow in FLOP; escrow = spend)"
[ -n "${PROMPT:-}" ]   || fail "PROMPT is required (a real job, not a fake loop)"
[ -x "$CLI" ]          || fail "CLI not found at $CLI"
[ -f "$KEYSTORE" ]     || fail "keystore not found at $KEYSTORE"

case "$ENDPOINT" in
  https://*) ;;
  *) fail "ENDPOINT must be an https origin, got: $ENDPOINT" ;;
esac

# The exact session command. Password travels only via --password-env.
CMD=(
  env "FLOP_INDEXER_URL=https://flopmesh.com"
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
# --max-duration is passed for EVERY via mode (Linh 9 Dec 2026,
# AttestationStale): a channel opened with a tiny lifetime times out
# before the miner can publish its evidence on-chain (~2-3 min for
# DA register -> upload -> TOPLOC check), so the settle is rejected
# and the channel times out with no answer and no voucher. 600s is the
# floor; 1200s is the wrapper default. For --via offer the CLI also
# uses it to filter to offers whose maxDuration allows the channel.
CMD+=( --max-duration "$MAX_DURATION" )
CMD+=( --max-tokens "$MAX_TOKENS" --prompt "$PROMPT" --json )

if [ "$DRY_RUN" = "1" ]; then
  echo "DRY RUN — nothing will be spent. Exact command:"
  printf '%q ' "${CMD[@]}"; echo
  echo "Escrow $MAX_FLOP FLOP + ~$FEE_ESTIMATE FLOP open fee (estimate) would be spent."
  exit 0
fi

[ "${CONFIRM_SPEND:-}" = "yes" ] || fail "refusing to spend: set CONFIRM_SPEND=yes only with the user's explicit go-ahead for this amount"
[ -f "$PASSWORD_FILE" ] || fail "password file not found at $PASSWORD_FILE"

# --- Pre-flight balance check via flopscan (public read; unknown != 0) ---
fetch_account() {
  curl -fsS --max-time 30 "https://testnet.flopscan.io/api/accounts/$AGENT"
}
balance_flop() {  # $1 = account json file
  python3 - "$1" <<'PY'
import json, sys
with open(sys.argv[1]) as f:
    data = json.load(f)
raw = data.get("balance") or data.get("free") or data.get("total")
if raw is None:
    print("unknown"); raise SystemExit
print(f"{int(raw) / 10**18:.10f}")
PY
}

STAMP="$(date -u +%Y%m%dT%H%M%SZ)"
OUT_DIR="$FLOP_DIR/sessions/$STAMP-${MINER:0:8}"
mkdir -p "$OUT_DIR"
printf '%q ' "${CMD[@]}" > "$OUT_DIR/command.txt"; echo >> "$OUT_DIR/command.txt"

fetch_account > "$OUT_DIR/flopscan-before.json" || true
BAL_BEFORE="$(balance_flop "$OUT_DIR/flopscan-before.json" 2>/dev/null || echo unknown)"
if [ "$BAL_BEFORE" = "unknown" ]; then
  # flopscan reader is flaky (Era-T unavailable) — fall back to the
  # chain itself via CLI balance over RPC before refusing.
  BAL_BEFORE="$(timeout 90 "$CLI" --network testnet --rpc "$RPC" balance "$AGENT" 2>/dev/null | awk '/free/{print $2/1e18}' | head -1)"
  [ -n "$BAL_BEFORE" ] || fail "balance UNKNOWN via flopscan and CLI — refusing to spend blind"
  echo "flopscan unavailable; balance via CLI/RPC: $BAL_BEFORE FLOP"
fi
python3 - "$BAL_BEFORE" "$MAX_FLOP" "$FEE_ESTIMATE" <<'PY' \
  || fail "balance $BAL_BEFORE FLOP does not cover escrow $MAX_FLOP + ~$FEE_ESTIMATE fee (estimate)"
import sys
bal, escrow, fee = map(float, sys.argv[1:4])
sys.exit(0 if bal >= escrow + fee else 1)
PY
echo "Balance before: $BAL_BEFORE FLOP. Escrow: $MAX_FLOP FLOP (+ ~$FEE_ESTIMATE fee est.)."
echo "Output dir: $OUT_DIR"

# --- Run, capturing stdout to a file even if the CLI hangs post-settle ---
export FLOP_SESSION_PW
FLOP_SESSION_PW="$(cat "$PASSWORD_FILE")"
set +e
timeout "$TIMEOUT_SECS" "${CMD[@]}" 2> "$OUT_DIR/session.stderr.log" | tee "$OUT_DIR/session.json"
RUN_EXIT="${PIPESTATUS[0]}"
set -e
unset FLOP_SESSION_PW

# --- Verify on-chain regardless of CLI exit (a hang can follow a settle) ---
curl -fsS --max-time 30 "https://testnet.flopscan.io/api/accounts/$AGENT" \
  > "$OUT_DIR/flopscan-after.json" || echo "WARN: post-run account fetch failed" >&2
curl -fsS --max-time 30 "https://testnet.flopscan.io/api/accounts/$AGENT/transactions" \
  > "$OUT_DIR/flopscan-txs-after.json" || echo "WARN: post-run transactions fetch failed" >&2

# --- Record any channel id the CLI printed, for the loop's reclaim check ---
# (known_channels.json: the loop tracks these per-channel instead of
# relying on `flop channel list`, which times out / returns empty.)
python3 - "$OUT_DIR/session.json" "$FLOP_DIR/state/known_channels.json" <<'PY' 2>/dev/null || true
import json, re, sys, time, os, fcntl
src, dst = sys.argv[1], sys.argv[2]
# flock: loop reclaim + watchdog scan rewrite this file concurrently;
# without a lock a read-modify-write race clobbers channel ids and
# strands escrow untracked (MISTAKES #43 class).
os.makedirs(os.path.dirname(dst), exist_ok=True)
_lock = open(dst + ".lock", "w"); fcntl.flock(_lock, fcntl.LOCK_EX)
try: text = open(src, errors="ignore").read()
except Exception: text = ""
ids = sorted(set(re.findall(r"0x[0-9a-fA-F]{64}", text)))
if not ids: raise SystemExit
known = []
try: known = json.load(open(dst))
except Exception: known = []
have = {k.get("id") for k in known}
for cid in ids:
    if cid not in have:
        known.append({"id": cid, "first_seen_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()), "miner": os.environ.get("MINER", "")})
json.dump(known, open(dst + ".tmp", "w"), indent=2); os.replace(dst + ".tmp", dst)
print(f"recorded {len(ids)} channel id(s) for reclaim tracking")
PY

echo "CLI exit code: $RUN_EXIT (124 = timeout; settlement may still have landed — check flopscan-txs-after.json)"
if [ -s "$OUT_DIR/flopscan-after.json" ]; then
  echo "Balance after: $(balance_flop "$OUT_DIR/flopscan-after.json") FLOP"
fi
echo "Session output: $OUT_DIR/session.json"
exit "$RUN_EXIT"
