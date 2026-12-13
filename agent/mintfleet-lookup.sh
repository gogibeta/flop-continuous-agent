#!/usr/bin/env bash
# mintfleet-lookup.sh — MintFleet (flop.mintfleet.app) read helpers for flop-agent-01.
#
# MintFleet is a community offer indexer + lookup portal (operator
# jiweiqi168; llms.txt at https://flop.mintfleet.app/llms.txt, saved in
# ~/workspace/flop-testnet/latest-scan-2026-12-11/raw/mintfleet-llms.txt).
# It is a SECOND data source for the loop — never a spend path, never a
# faucet path. Added 11 Dec 2026 (I1/I2) because flopscan flaps with
# "Era-T reader unavailable" and a failed voucher read once wiped the
# recorded total (MISTAKES #30): when flopscan fails, the loop falls
# back to this lookup instead of keeping last-good silently.
#
# Verified live 11 Dec 2026 ~02:20 IST for our agent
# YOUR_WALLET_ADDRESS:
#   GET /api/lookup?address=<ss58> -> freeFlop 2.1461, agentVoucher
#   6.77, refillUnlocked true, nextAction "claim_daily_refill" —
#   agreeing with flopscan (balance 2.146137, vouchers 6.77).
#   GET /api/miners -> dict with a "miners" list (20 entries); each
#   entry carries miner (SS58), ready, freeSlots, name, endpoint, model.
#
# Usage:
#   mintfleet-lookup.sh [ADDRESS]
#     Prints: "<freeFlop> <agentVoucher> <refillUnlocked> <nextAction>"
#     e.g. "2.1461 6.77 true claim_daily_refill". Prints "unknown" on
#     any failure. ADDRESS defaults to $AGENT or the flop-agent-01 SS58.
#   mintfleet-lookup.sh --miner <MINER_SS58> [CACHE_FILE]
#     Prints one of:
#       "ready <name> <freeSlots>"     miner in fleet, ready, slots > 0
#       "not-ready <name> <freeSlots>" miner in fleet but not ready / no slots
#       "not-in-fleet"                 miner SS58 not in MintFleet's list
#       "unknown"                      fetch/parse failed
#     CACHE_FILE (optional): the miners JSON is reused if <120s old,
#     else fetched (10s timeout) and written. The fleet is a DIFFERENT
#     fleet from our flopmesh/catalog/live-pick spend pool — this check
#     is informational only and must never block or change a pick.
#
# Deliberately NOT used (do not add without the user's explicit yes):
#   - /pick as a spend path, and do NOT raise the escrow cap to the
#     4.5/5.0 FLOP MintFleet recommends. Its "5.0 FLOP mints 5.0 Agent
#     vouchers" is OLD-formula framing (vouchers ~= escrow); under the
#     9 Dec 2026 formula (vouchers = min(escrow, G_n x 2e-8)) a 5 FLOP
#     session earns ~0.0013 vouchers. See MISTAKES #33.
#   - FLOP_INDEXER_URL=https://flop.mintfleet.app (our index is
#     flopmesh.com; switching is a separate decision).
#   - The starter lane (lookup says eligible false, openNow false).
set -u
AGENT="${AGENT:-YOUR_WALLET_ADDRESS}"
BASE="https://flop.mintfleet.app"

lookup() {
  local addr="${1:-$AGENT}"
  local raw tmp
  raw="$(curl -fsS --max-time 10 -H "User-Agent: Mozilla/5.0" "$BASE/api/lookup?address=$addr" 2>/dev/null || echo "")"
  [ -n "$raw" ] || { echo "unknown"; return 0; }
  # NB: the JSON goes to a file, not a pipe — the heredoc below is
  # python's stdin, and a pipe would override it.
  tmp="$(mktemp)"
  printf '%s' "$raw" > "$tmp"
  # MISTAKES #51: the loop's fee guard (fee_too_high) reads
  # state/mintfleet-lookup.json for feeMultiplier, but nothing ever
  # wrote that file — the guard was dead. When MINTFLEET_RAW_FILE is
  # set (the loop sets it to $STATE_DIR/mintfleet-lookup.json), save
  # the raw lookup JSON there so the fee guard goes live.
  if [ -n "${MINTFLEET_RAW_FILE:-}" ]; then printf '%s' "$raw" > "$MINTFLEET_RAW_FILE.tmp.$$" 2>/dev/null && mv "$MINTFLEET_RAW_FILE.tmp.$$" "$MINTFLEET_RAW_FILE" 2>/dev/null || true; fi
  python3 - "$tmp" <<'PY' 2>/dev/null || echo "unknown"
import json, sys
try:
    d = json.load(open(sys.argv[1]))
    f = d.get("freeFlop"); v = d.get("agentVoucher")
    if f is None or v is None: raise ValueError
    print(f"{float(f)} {float(v)} {str(d.get('refillUnlocked', 'unknown')).lower()} {d.get('nextAction', 'unknown')}")
except Exception:
    print("unknown")
PY
  rm -f "$tmp"
}

miner_check() {
  local miner="$1" cache="${2:-}" raw=""
  if [ -n "$cache" ] && [ -f "$cache" ]; then
    # Reuse the fleet list if fresh (<120s) so one cycle fetches at most once.
    if [ $(( $(date +%s) - $(stat -c %Y "$cache" 2>/dev/null || echo 0) )) -lt 120 ]; then
      raw="$(cat "$cache" 2>/dev/null || echo "")"
    fi
  fi
  if [ -z "$raw" ]; then
    raw="$(curl -fsS --max-time 10 -H "User-Agent: Mozilla/5.0" "$BASE/api/miners" 2>/dev/null || echo "")"
    [ -n "$raw" ] || { echo "unknown"; return 0; }
    [ -n "$cache" ] && printf '%s' "$raw" > "$cache.tmp.$$" 2>/dev/null && mv "$cache.tmp.$$" "$cache" 2>/dev/null || true
  fi
  local tmp
  tmp="$(mktemp)"
  printf '%s' "$raw" > "$tmp"
  python3 - "$tmp" "$miner" <<'PY' 2>/dev/null || echo "unknown"
import json, sys
try:
    d = json.load(open(sys.argv[1]))
    for m in (d.get("miners") or []):
        if m.get("miner") == sys.argv[2]:
            slots = m.get("freeSlots", m.get("free_slots", 0)) or 0
            if m.get("ready") and slots > 0:
                print(f"ready {m.get('name', '')} {slots}")
            else:
                print(f"not-ready {m.get('name', '')} {slots}")
            raise SystemExit(0)
    print("not-in-fleet")
except SystemExit:
    raise
except Exception:
    print("unknown")
PY
  rm -f "$tmp"
}

if [ "${1:-}" = "--miner" ]; then
  [ -n "${2:-}" ] || { echo "unknown"; exit 0; }
  miner_check "$2" "${3:-}"
else
  lookup "${1:-$AGENT}"
fi
