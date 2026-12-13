#!/usr/bin/env bash
# low-balance-spend.sh — diagnostic picker for refill-locked wallets.
#
# The live spend path is integrated into flop-loop.sh (authorised
# 13 Dec 2026, one friend first via state/low_balance_enabled). This
# standalone script deliberately does NOT spend: a second spender would
# bypass the loop's attempt accounting, fleet registry, cooldowns and
# proven-outcome classification. It reports whether the wallet can
# afford the bootstrap session at the current live fee.
#
# Bootstrap arithmetic:
#   miner_paid = 85% of escrow
#   refill gate = 0.425 miner_paid  => escrow must be >= 0.5
#   preferred escrow = 0.6 (miner_paid 0.51) when affordable
#   reserve = 0.05 while balance < 3
#   fee gate = live fee <= 1.0 and <= 50% of escrow
#   MAX_TOKENS = 1536, ~900-word prompt, duration 600-1200s
#
# Usage:
#   low-balance-spend.sh [--agent-dir DIR]
#   low-balance-spend.sh --live   # refuses; loop owns spending
set -uo pipefail

AGENT_DIR="${FLOP_DIR:-$(cd "$(dirname "$0")" && pwd)}"
while [ "$#" -gt 0 ]; do
  case "$1" in
    --agent-dir) AGENT_DIR="${2:?--agent-dir needs a directory}"; shift 2 ;;
    --live)
      echo "REFUSED: standalone --live is disabled; flop-loop.sh owns low-balance spending (enable with state/low_balance_enabled on ONE agent first)."
      exit 2
      ;;
    -h|--help)
      echo "Usage: $0 [--agent-dir DIR]  # diagnostic only, never spends"
      exit 0
      ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done

STATE_DIR="$AGENT_DIR/state"
ADDR="$(sed -n '1p' "$AGENT_DIR/keys/.identity" 2>/dev/null || true)"
BALANCE="$(cat "$STATE_DIR/balance" 2>/dev/null || echo unknown)"
REFILL="$(cat "$STATE_DIR/mintfleet_refill_unlocked" 2>/dev/null || echo unknown)"
FEE="$(python3 - "$STATE_DIR/live-pick.json" "$STATE_DIR/mintfleet-lookup.json" <<'PY' 2>/dev/null || echo ""
import json, os, sys, time
now = time.time()
def age(path):
    try: return now - os.path.getmtime(path)
    except Exception: return 999999
if age(sys.argv[1]) <= 180:
    try:
        fee = float(json.load(open(sys.argv[1])).get("network_open_fee_flop_now"))
        if 0 < fee <= 1.0:
            print(f"{fee:.6f}"); raise SystemExit(0)
    except SystemExit:
        raise
    except Exception:
        pass
if age(sys.argv[2]) <= 300:
    try:
        mult = float(json.load(open(sys.argv[2])).get("feeMultiplier"))
        if mult > 1e12: mult /= 1e18
        fee = 0.05 if mult < 2 else max(0.05, 0.0125 * mult)
        if fee <= 1.0: print(f"{fee:.6f}")
    except Exception:
        pass
PY
)"

echo "agent=${ADDR:-unknown}"
echo "balance=$BALANCE refill_unlocked=$REFILL live_fee=${FEE:-unknown}"
echo "session_shape=max_tokens=1536 prompt_words~900 duration=600-1200 reserve=0.05"
if [ -z "$FEE" ] || [ "$BALANCE" = "unknown" ]; then
  echo "decision=REFUSE reason=no fresh live fee or balance unread"
  exit 0
fi

python3 - "$BALANCE" "$FEE" "$STATE_DIR/cheapest.json" <<'PY'
import json, sys
balance, fee = float(sys.argv[1]), float(sys.argv[2])
reserve = 0.05 if balance < 3 else 1.2
max_escrow = max(0.0, balance - fee - reserve)
print(f"reserve={reserve} max_affordable_escrow={max_escrow:.6f}")
for escrow in (0.6, 0.5):
    covered = balance >= escrow + fee + reserve
    ratio_ok = fee <= 0.5 * escrow
    print(
        f"escrow={escrow:.1f} miner_paid={0.85*escrow:.3f} "
        f"covered={str(covered).lower()} fee_ratio_ok={str(ratio_ok).lower()}"
    )
try:
    candidates = json.load(open(sys.argv[3])).get("cheapest_le_cap") or []
except Exception:
    candidates = []
usable = []
for c in candidates:
    try:
        chosen = max(0.5, float(c.get("minEscrow")))
        duration = int(float(c.get("maxDuration") or 0))
    except Exception:
        continue
    if duration >= 600 and chosen <= max_escrow and fee <= 0.5 * chosen:
        usable.append(c)
print(f"merged_candidates={len(candidates)} currently_usable={len(usable)}")
for c in usable[:5]:
    print(
        "candidate "
        f"miner={c.get('miner','')} model={c.get('model_slug','')} "
        f"min_escrow={c.get('minEscrow')} duration={c.get('maxDuration')} "
        f"settle_rate={c.get('settleRate')}"
    )
if usable:
    print("decision=LOOP_CAN_TRY reason=affordable signed-offer candidate exists")
else:
    print("decision=REFUSE reason=fee/affordability or no usable signed offer")
PY
