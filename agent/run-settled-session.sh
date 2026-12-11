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
KEYSTORE="${KEYSTORE:-$FLOP_DIR/keys/agent-01.json}"
PASSWORD_FILE="${PASSWORD_FILE:-$FLOP_DIR/keys/.password}"
AGENT="YOUR_WALLET_ADDRESS"
VIA="${VIA:-offer}"
RPC="${RPC:-}"
MAX_DURATION="${MAX_DURATION:-1200}"
# Open-tx fee: post-8-Dec fee cap, open fee ~0.05 FLOP (friend's
# fresh-wallet deploy, docs/LESSONS-2026-12-11.md); 0.15 is headroom
# (was 0.77 pre-fix, which over-estimated and refused sessions that
# would have passed). Live-pick force sessions quote ~0.05 FLOP.
# Default depends on VIA unless FEE_ESTIMATE was explicitly set.
if [ -z "${FEE_ESTIMATE+x}" ]; then
  if [ "$VIA" = "force" ]; then FEE_ESTIMATE="0.10"; else FEE_ESTIMATE="0.15"; fi
fi
# Fee cap (MISTAKES #51): the loop enforced FEE_MAX_FLOP=1.0 only on the
# force path; catalog/offer never compared any fee against 1.0. The
# wrapper is the last line of defence (it sees the actual fee estimate
# for every path), so it refuses here if the estimate exceeds the cap.
FEE_MAX="${FEE_MAX:-1.0}"
# Wrapper wall-clock timeout for the CLI. MUST exceed MAX_DURATION:
# the CLI needs the full channel lifetime to generate and close, plus
# a buffer for startup/shutdown. The old default (600s) killed the
# CLI at 10 min, halfway through every 1200s session (exit 124, empty
# session.json, channel left open for reclaim) — MISTAKES #38.
# Raised 300 -> 600 buffer (1800s total) 11 Dec 2026, MISTAKES #41:
# a 1200s session plus open/close overhead can exceed 1500s, and a
# timeout kill before the CLI prints JSON means no voucher even if the
# miner delivered.
TIMEOUT_SECS="${TIMEOUT_SECS:-$((MAX_DURATION + 600))}"
# Default 1536 (was 8192, before that 2048, before that 96): the
# friend's fresh-wallet deploy (docs/LESSONS-2026-12-11.md) verified
# live that --max-tokens 4096 makes every offer session fail matching
# and ~3500-word prompts hang miner close and strand escrow. The
# working point is ~1200-word prompts with 1536 tokens and escrow
# ~0.9 — long enough to earn on compute, short enough to settle.
# 96 truncated replies to "length".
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
# Indexer is the MAILBOX (switched from flopmesh 11 Dec 2026, neko_smg):
# the mailbox is where miners post offers, it honors the SDK's
# /api/session-offers params, and the loop validates picks on it too —
# so the pick and the CLI's lookup finally read the same index.
# Verified live 11 Dec: mailbox returns the same row shape as flopmesh.
CMD=(
  env "FLOP_INDEXER_URL=https://mailbox.testnet.flop.network"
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
    BAL_BEFORE="$("$MF_HELPER" "$AGENT" 2>/dev/null | awk '{print $1}')"
    [ -n "$BAL_BEFORE" ] && [ "$BAL_BEFORE" != "unknown" ] && echo "Balance before (mintfleet fallback): $BAL_BEFORE FLOP"
  fi
fi
[ -n "$BAL_BEFORE" ] && [ "$BAL_BEFORE" != "unknown" ] || fail "balance UNKNOWN from flopscan and mintfleet — refusing to spend blind"
python3 - "$BAL_BEFORE" "$MAX_FLOP" "$FEE_ESTIMATE" "$FEE_MAX" <<'PY' \
  || fail "balance $BAL_BEFORE FLOP does not cover escrow $MAX_FLOP + ~$FEE_ESTIMATE fee (estimate)"
import sys
bal, escrow, fee, cap = map(float, sys.argv[1:5])
sys.exit(0 if bal >= escrow + fee and fee <= cap else 1)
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
# MISTAKES #51: the old recorder stored EVERY 64-hex in session.json as
# a "channel id" — including settle-tx hashes and block hashes. That
# polluted known_channels.json AND masked the fallbacks below: the
# fallback guards checked "session.json has any 64-hex", so a session
# whose session.json held only a tx hash (no channel id) skipped both
# fallbacks and the real channel id was never recovered. Now the
# recorder only stores 64-hex values appearing near the word "channel"
# (the CLI prints the id in a channel context); anything else is left
# for the fallbacks, which read the authoritative open-tx event.
flock -w 60 "$FLOP_DIR/state/known_channels.lock" python3 - "$OUT_DIR/session.json" "$FLOP_DIR/state/known_channels.json" <<'PY' 2>/dev/null || true
import json, re, sys, time, os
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
        known.append({"id": cid, "first_seen_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()), "miner": os.environ.get("MINER", "")})
os.makedirs(os.path.dirname(dst), exist_ok=True)
json.dump(known, open(dst, "w"), indent=2)
print(f"recorded {len(ids)} channel id(s) for reclaim tracking")
PY

# Fallback guard helper (MISTAKES #51): the fallbacks run only when the
# primary recorder found no channel id. The check mirrors the recorder:
# a 64-hex counts only if it appears near the word "channel" — a bare
# tx hash in session.json must NOT suppress the fallbacks.
session_has_channel_id() {
  python3 -c 'import re,sys
t=open(sys.argv[1],errors="ignore").read()
print(1 if any("channel" in t[max(0,m.start()-60):m.end()+60].lower() for m in re.finditer(r"0x[0-9a-fA-F]{64}", t)) else 0)' "$1" 2>/dev/null || echo 0
}
# --- Fallback (MISTAKES #33): the CLI sometimes dies or hangs before printing
# JSON, leaving session.json empty — then the block above records nothing and
# the channel is invisible to the loop's reclaim, so its escrow sits locked
# until a manual audit (10 Dec 2026: five channels, 4.22 FLOP, found only by
# auditing session dirs + flopscan tx history). If session.json holds no
# channel id, recover it from the open tx in flopscan-txs-after.json via the
# ChannelOpened / ForceOpenRequested event. Read-only chain query; silent
# no-op on any failure (flopscan flap, RPC down, no open tx this session).
if [ "$(session_has_channel_id "$OUT_DIR/session.json")" = "0" ]; then
  OPEN_TX=$(python3 - "$OUT_DIR/flopscan-txs-after.json" "$AGENT" <<'PY' 2>/dev/null || true
import json, sys
try: txs = json.load(open(sys.argv[1]))
except Exception: raise SystemExit
agent = sys.argv[2]
best = None
for t in (txs if isinstance(txs, list) else []):
    m = str(t.get("method", ""))
    if not (m.startswith("openChannel") or m == "forceOpen"): continue
    if t.get("sender") != agent: continue
    if t.get("success") is not True: continue
    if not t.get("hash") or not t.get("blockHash"): continue
    if best is None or (t.get("timestamp") or 0) > (best.get("timestamp") or 0):
        best = t
if best: print(best["hash"], best["blockHash"])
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
    timeout 90 node "$FLOP_DIR/find-channel-by-tx.mjs" "$1" "$AGENT" "$2" > "$OUT_DIR/.events.tmp" 2>/dev/null || true
    flock -w 60 "$FLOP_DIR/state/known_channels.lock" python3 - "$OUT_DIR/.events.tmp" "$FLOP_DIR/state/known_channels.json" "$AGENT" <<'PY' 2>/dev/null || true
import json, re, sys, time, os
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
    known.append({"id": cid, "first_seen_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()), "miner": os.environ.get("MINER", ""), "recovered_from": "wrapper-fallback:open-tx-event"})
    os.makedirs(os.path.dirname(dst), exist_ok=True)
    json.dump(known, open(dst, "w"), indent=2)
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
if [ "$(session_has_channel_id "$OUT_DIR/session.json")" = "0" ]; then
  flock -w 60 "$FLOP_DIR/state/known_channels.lock" python3 - "$OUT_DIR/session.stderr.log" "$FLOP_DIR/state/known_channels.json" <<'PY' 2>/dev/null || true
import json, re, sys, time, os
src, dst = sys.argv[1], sys.argv[2]
try: text = open(src, errors="ignore").read()
except Exception: raise SystemExit
m = re.search(r'0x[0-9a-fA-F]{64}', text)
if not m: raise SystemExit
cid = m.group(0)
known = []
try: known = json.load(open(dst))
except Exception: known = []
if cid not in {k.get("id") for k in known}:
    known.append({"id": cid, "first_seen_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()), "miner": os.environ.get("MINER", ""), "recovered_from": "wrapper-fallback:stderr-channel-id"})
    os.makedirs(os.path.dirname(dst), exist_ok=True)
    json.dump(known, open(dst, "w"), indent=2)
    print(f"fallback: recovered channel {cid} from session stderr")
PY
fi

echo "CLI exit code: $RUN_EXIT (124 = timeout; settlement may still have landed — check flopscan-txs-after.json)"
if [ -s "$OUT_DIR/flopscan-after.json" ]; then
  echo "Balance after: $(balance_flop "$OUT_DIR/flopscan-after.json") FLOP"
fi
echo "Session output: $OUT_DIR/session.json"
exit "$RUN_EXIT"
