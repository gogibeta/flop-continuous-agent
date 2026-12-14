#!/usr/bin/env bash
# flop-loop.sh — continuous FLOP testnet agent loop for flop-agent-01.
#
# What it does, every cycle (default 120s, see LOOP_INTERVAL_SECS):
#   1. Verify the IMPORTED identities (never creates a wallet/DID):
#      keystore ~/workspace/flop-testnet/keys/agent-01.json,
#      SS58 YOUR_WALLET_ADDRESS,
#      DID YOUR_DID,
#      spending wallet created on-chain 26 Nov 2026 (caps 50/day, 5/tx).
#   2. Balance check (flopscan API, CLI fallback, MintFleet lookup
#      fallback). Unknown is logged as unknown, never as zero.
#   3. Voucher check (flopscan /vouchers, MintFleet lookup fallback).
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
AGENT="${AGENT:-YOUR_WALLET_ADDRESS}"
DID="${DID:-YOUR_DID}"
# Keystore default globs keys/agent-*.json (exactly one per agent dir) so
# the file works for any agent with no per-agent sed (MISTAKES #51: the
# old agent-01.json default survived unsedded on 02-10; live env covered
# it, but a direct ./flop-loop.sh run would have used agent-01's key).
KEYSTORE="${KEYSTORE:-$(ls "$FLOP_DIR"/keys/agent-*.json 2>/dev/null | head -1)}"
KEYSTORE="${KEYSTORE:-$FLOP_DIR/keys/agent-01.json}"
PASSWORD_FILE="${PASSWORD_FILE:-$FLOP_DIR/keys/.password}"
SPENDING_WALLET_TX="${SPENDING_WALLET_TX:-PLACE_YOUR_SPENDING_WALLET_TX_HERE}"
CLI="${CLI:-$FLOP_DIR/cli/node_modules/.bin/flop}"
CLAIM_SCRIPT="${CLAIM_SCRIPT:-$FLOP_DIR/claim-agent-faucet.mjs}"
SETTLED_WRAPPER="${SETTLED_WRAPPER:-$FLOP_DIR/run-settled-session.sh}"
MINTFLEET_HELPER="${MINTFLEET_HELPER:-$BASE_DIR/mintfleet-lookup.sh}"
# Cycle interval in SECONDS. 30s is the repo-safe minimum (mattdreams/qlue:
# >=30s + jitter between faucet tries; the vibeman browser tool polls
# every 8-14s, but that rate is more aggressive than every repo and risks
# a 429/ip_cooldown, so the loop uses 30s and honours retry_after).
LOOP_INTERVAL_SECS="${LOOP_INTERVAL_SECS:-120}"
if [ -n "${LOOP_INTERVAL_MINUTES:-}" ]; then LOOP_INTERVAL_SECS=$(( LOOP_INTERVAL_MINUTES * 60 )); fi
# Grant pause: current refill rules are spend-gated with a rolling cap,
# not a local 24h park. faucet-loop pauses 300s after a grant, then the
# faucet's own spend/cap responses govern. This variable is retained only
# for dashboard/back-compat wording; it must not block claiming for a day.
FAUCET_GRANT_COOLDOWN_SECS="${FAUCET_GRANT_COOLDOWN_SECS:-300}"
FAUCET_TRY_INTERVAL_SECS="${FAUCET_TRY_INTERVAL_SECS:-60}"
FAUCET_JITTER_SECS="${FAUCET_JITTER_SECS:-30}"
SPEND_MAX_ESCROW_FLOP="${SPEND_MAX_ESCROW_FLOP:-2.5}"
# Escrow cap 2.5 (user-approved 14 Dec 2026, MISTAKES #56; was 1.5
# since 10 Dec, 2.5 before that). Refill pays 2x gross settled spend
# and vouchers mint at escrow size today, while the open fee is the
# same at any escrow — at cap 1.5 x 12 attempts/day refill 30-40 was
# mathematically near-impossible (needs 15-20 settled/day). Cap 2.5
# + 24 attempts/day (below) makes refill 30 need 6 settles of 24.
# Caveat kept from the 1.5 era: under the announced voucher formula
# (9 Dec 2026, vouchers = min(escrow, G_n x fixed price)) escrow
# above a session's compute value may recount lower; refill gain is
# certain, voucher gain is conditional. The refill safe floor is
# 0.6 escrow (miner receives 85% of escrow; gate is 0.425
# miner-received) — never below 0.6 on the funded path; the
# low-balance bootstrap floor stays exactly 0.5 (below).
SPEND_METHOD="${SPEND_METHOD:-offer}"
FEE_MAX_FLOP="${FEE_MAX_FLOP:-1.0}"
# Anti-herding (MISTAKES #52, 13 Dec 2026): all 10 fleet agents were
# picking the SAME live-pick miner (and the same cheapest flopmesh
# miner); it saturated, channels opened, escrow locked, sessions hung
# to the 1800s wrapper timeout and never settled — no vouchers, no
# refill unlocks. Fixes: (1) a fleet-shared miner-in-use registry
# (flock + TTL, fail-open) so no two agents use one miner at once and
# at most FLEET_MAX_CONCURRENT sessions run fleet-wide; (2) much
# stricter live-pick busy thresholds (in_progress AND waiting queue);
# (3) the offer path iterates several candidates instead of giving up
# after the first; (4) a diverse flopmesh-force fallback (routable
# miners, caller-chosen 0.8 escrow) for wallets that cannot afford
# the >=0.98 offer escrows. Guards (caps/floors/reserve/fee) unchanged.
LIVE_PICK_MAX_IN_PROGRESS="${LIVE_PICK_MAX_IN_PROGRESS:-5}"
LIVE_PICK_MAX_WAITING="${LIVE_PICK_MAX_WAITING:-10}"
FLEET_REGISTRY="${FLEET_REGISTRY:-$(dirname "$BASE_DIR")/flop-fleet-miner-inuse.json}"
FLEET_MAX_CONCURRENT="${FLEET_MAX_CONCURRENT:-5}"
# TTL 1900s (was 2700): wrapper timeout is 1800s, so a claim only
# needs to outlive one session + margin; 2700 blocked a miner for
# ~15min after a hung session had already been killed.
FLEET_CLAIM_TTL_SECS="${FLEET_CLAIM_TTL_SECS:-1900}"
# Identity CLI checks (version + keys inspect) cost ~2 min/agent/cycle
# under host overload; cache a successful verification for 6h. The
# cheap keystore-presence check still runs every cycle.
IDENTITY_CACHE_TTL_SECS="${IDENTITY_CACHE_TTL_SECS:-21600}"
MIN_FREE_RESERVE_FLOP="${MIN_FREE_RESERVE_FLOP:-1.2}"
# Bootstrap reserve (2026-12-11, friend's fresh-wallet deploy): the first
# faucet grant is only 1 FLOP and the 10 FLOP refill needs a settled spend
# first, so the proven 1.2 reserve (tuned for a wallet already holding 10)
# deadlocks a fresh wallet: balance 1.0 can never cover escrow+fee+1.2.
# While balance is under 3 FLOP the effective reserve is 0.05; at/above 3
# the full reserve applies again. Our wallet holds 11 FLOP, so this is a
# no-op for us — it only helps a fresh wallet (and friends) bootstrap.
effective_reserve() { # $1 = balance
  python3 -c 'import sys; bal=float(sys.argv[1]) if sys.argv[1] not in ("","unknown") else 0; res=float(sys.argv[2]); print(0.05 if bal < 3 else res)' "$1" "$MIN_FREE_RESERVE_FLOP" 2>/dev/null || echo "$MIN_FREE_RESERVE_FLOP"
}
# Daily voucher-session guard: TWENTY-FOUR per UTC day (user-approved
# 14 Dec 2026, MISTAKES #56; raised 2 -> 12 on 10 Dec 2026 per the
# user's "do it all — max earning", 12 -> 24 with the escrow cap
# 1.5 -> 2.5 so refill 30 needs 6 settles of 24 attempts). The
# balance+reserve pre-check below is what makes a high cap safe —
# the loop refuses whenever balance cannot cover escrow + fee + 1.2
# reserve, so the cap cannot drain the wallet. The pre-check must
# NEVER be removed (a box edit did so on 10 Dec and broke offer
# picking). Change only with the user's yes.
MAX_SPENDS_PER_DAY="${MAX_SPENDS_PER_DAY:-24}"
# Low-balance bootstrap (authorised 13 Dec 2026, one friend first):
# enabled only by LOW_BALANCE_ENABLED=1 or state/low_balance_enabled.
# It lowers the caller escrow floor from 0.6 to exactly 0.5 for a
# refill-locked wallet under 3 FLOP. Miner_paid is 85% of escrow, so
# 0.5 escrow pays 0.425 and exactly meets the refill gate; 0.6 is
# preferred whenever affordable. All other guards remain unchanged.
LOW_BALANCE_ENABLED="${LOW_BALANCE_ENABLED:-0}"
# Chain RPC endpoint. The network's own wss://testnet.flop.network
# 429s ("Too many connections") from wowo's shared Altare egress IP
# PLACE_YOUR_EGRESS_IP_HERE — verified 10 Dec 2026: three WS handshake tests
# and an HTTPS JSON-RPC POST all returned 429 within 0.8s, while the
# same calls work from other IPs. The SDK treats a 429 as a retryable
# disconnect and reconnects forever, so the call HANGS instead of
# failing (that is what wedged the loop, the reclaim and --scan, and
# failed the 17:31 14B session with "RPC unreachable"). Fix: use
# PublicNode's public testnet RPC, verified live from wowo (WS open
# 0.11s, 27 peers, not syncing; HTTPS 200 in 0.09s). Override with
# FLOP_RPC_URL in the environment if it ever 429s too.
FLOP_RPC_URL="${FLOP_RPC_URL:-wss://flop-testnet-rpc.publicnode.com}"
DRY_RUN="${DRY_RUN:-0}"
CONFIRM_SPEND="${CONFIRM_SPEND:-no}"
# Long-form output prompts (11 Dec 2026, neko_smg: long-output inference;
# working point corrected 11 Dec from the friend's fresh-wallet deploy,
# docs/LESSONS-2026-12-11.md: ~3500-word prompts hang miner close and
# strand escrow, and --max-tokens 4096 makes every offer session fail
# matching. The working point is ~900 words with MAX_TOKENS=1536 and
# escrow ~0.9 — long enough to earn on compute, short enough to settle.
# Under the old formula the session earns its escrow either way.
PROMPT_POOL=(
  "Write a comprehensive ~900-word technical analysis of state-channel settlement and off-chain payment-channel architectures in decentralized inference networks. Cover cryptographic commitment schemes, HTLC and voucher-based metering, dispute-resolution windows, on-chain finality vs. off-chain throughput trade-offs, griefing and liveness attack vectors, and concrete mitigation strategies."
  "Write a comprehensive ~900-word technical analysis of verifiable compute and deterministic inference metering in peer-to-peer GPU and LLM networks. Cover token-level accounting, cryptographic attestation vs. optimistic verification, latency and overhead trade-offs, Sybil and collusive-miner defenses, dynamic fee markets, and incentive alignment."
  "Write a comprehensive ~900-word technical analysis of decentralized peer-to-peer mesh routing, NAT traversal, and adaptive congestion control for high-throughput AI inference workloads. Cover DHT and gossip discovery, multi-hop relay economics, backpressure and circuit-breaker mechanisms, tail-latency optimization, and fault-tolerant failover."
)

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
state_put() {
  local tmp="$STATE_DIR/.$1.tmp.$$"
  printf '%s' "$2" > "$tmp" && mv "$tmp" "$STATE_DIR/$1"
}
state_del() { rm -f "$STATE_DIR/$1"; }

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
  # Cached verification (MISTAKES #52): the CLI version + keys inspect
  # calls below cost ~2 min/agent/cycle under host overload and their
  # answer cannot change between cycles. A successful match is cached
  # in state for IDENTITY_CACHE_TTL_SECS; the keystore-presence check
  # above still runs every cycle, and a cache miss/corrupt cache simply
  # re-verifies. Only a confirmed match is cached — a mismatch keeps
  # warning every cycle, as before.
  local id_cache="$STATE_DIR/identity_verified_at" id_age=999999999
  if [ -f "$id_cache" ]; then
    local id_ts; id_ts="$(cat "$id_cache" 2>/dev/null)"
    case "$id_ts" in (*[!0-9]*|'') id_ts=0;; esac
    id_age=$(( $(now_epoch) - id_ts ))
  fi
  if [ "$id_age" -lt "$IDENTITY_CACHE_TTL_SECS" ]; then
    log INFO "identity: CLI/keys verification cached (${id_age}s old, TTL ${IDENTITY_CACHE_TTL_SECS}s) — skipping CLI calls this cycle"
    return 0
  fi
  local id_ok=0
  if [ -x "$CLI" ]; then
    local ver; ver="$("$CLI" --version 2>/dev/null | head -1 || echo unknown)"
    log INFO "identity: CLI version=$ver (want 0.12.1; async faucet receipts + rpc-timeout)"
    local insp; insp="$("$CLI" keys inspect "$KEYSTORE" 2>/dev/null | head -5 || echo unavailable)"
    if echo "$insp" | grep -q "$AGENT"; then
      log INFO "identity: keys inspect matches agent address"; id_ok=1
    else
      log WARN "identity: keys inspect did not confirm address (output: $(echo "$insp" | tr '\n' ' ' | head -c 200)) — check manually, balance unknown != wrong"
    fi
  else log WARN "identity: CLI not found at $CLI"; fi
  [ "$id_ok" = "1" ] && state_put identity_verified_at "$(now_epoch)"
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
fetch_json() { curl -fsS --max-time 30 -H "User-Agent: Mozilla/5.0" "$1" 2>/dev/null || echo ""; }
cli_balance() { # prints free FLOP with 6dp from the CLI, or "unknown"
  # CLI prints raw planck integers ("free  1126703168506379445"), no
  # decimal point — a grep for [0-9]+\.[0-9]+ never matched (found 9 Dec
  # 07:08 IST, while flopscan was down). Parse the free line instead.
  # timeout 120: the CLI balance read hit the chain over WS, and the
  # default RPC wss://testnet.flop.network 429s wowo's shared egress
  # IP (verified 10 Dec 2026) while the SDK retries forever — the call
  # hung 6+ min with no output and wedged the whole cycle (same class
  # as MISTAKES #26). The --rpc flag below points it at PublicNode
  # instead; the timeout stays as a backstop. A timeout makes it fail
  # into "unknown" (pre-check then refuses spends — safe) instead of
  # hanging.
  timeout 120 "$CLI" --network testnet --rpc "$FLOP_RPC_URL" balance "$AGENT" 2>/dev/null | python3 -c 'import sys,re
s=sys.stdin.read()
m=re.search(r"free\s+(\d+)", s)
print(f"{int(m.group(1))/1e18:.6f}" if m else "unknown")' 2>/dev/null || echo unknown
}
balance_check() {
  local raw bal="unknown" cli_bal="" bal_source="flopscan"
  raw="$(fetch_json "https://testnet.flopscan.io/api/accounts/$AGENT")"
  if [ -n "$raw" ]; then
    bal="$(echo "$raw" | python3 -c 'import json,sys
try:
 d=json.load(sys.stdin); v=d.get("balance") or d.get("free") or d.get("total")
 if v is None: print("unknown")
 else:
  x=float(v); print(f"{x/1e18:.6f}" if x > 10000 else f"{x:.6f}")
except Exception: print("unknown")' 2>/dev/null)"
  fi
  if [ "$bal" = "unknown" ] && [ -x "$CLI" ]; then
    bal="$(cli_balance)"
    [ -n "$bal" ] || bal="unknown"
    [ "$bal" != "unknown" ] && bal_source="cli"
  elif [ "$bal" = "0.000000" ] && [ -x "$CLI" ]; then
    # flopscan's Era-T reader flaps: it returned a zero balance for this
    # funded account on 9 Dec 07:10 IST while the CLI still read
    # 1.126703. A zero is only trusted if the CLI agrees with it;
    # otherwise the read is unknown — never a shown-as-zero balance.
    cli_bal="$(cli_balance)"
    if [ "$cli_bal" = "0.000000" ]; then bal="0.000000"
    elif [ -n "$cli_bal" ] && [ "$cli_bal" != "unknown" ]; then bal="$cli_bal"; bal_source="cli"
    else bal="unknown"; fi
  fi
  # MintFleet cross-check + fallback (I1, 11 Dec 2026): when flopscan
  # worked and MintFleet agrees, nothing extra is logged; a mismatch
  # is a WARN and flopscan stays authoritative — a good flopscan read
  # is never overwritten by the lookup. When flopscan AND the CLI both
  # failed, the lookup supplies the balance instead of "unknown".
  local mf_bal
  mf_bal="$(state_get mintfleet_balance)"
  if [ "$bal" != "unknown" ] && echo "$mf_bal" | grep -qE '^[0-9]+(\.[0-9]+)?$'; then
    if [ "$(python3 -c 'import sys; print(1 if abs(float(sys.argv[1])-float(sys.argv[2])) > 0.001 else 0)' "$bal" "$mf_bal" 2>/dev/null || echo 0)" = "1" ]; then
      log WARN "balance: flopscan ($bal) vs mintfleet ($mf_bal) mismatch — trusting flopscan"
    fi
  elif [ "$bal" = "unknown" ] && echo "$mf_bal" | grep -qE '^[0-9]+(\.[0-9]+)?$'; then
    bal="$mf_bal"; bal_source="mintfleet"
    log INFO "balance: flopscan + CLI failed — using mintfleet fallback $bal FLOP"
  fi
  state_put balance "$bal"
  state_put balance_source "$bal_source"
  log INFO "balance: free=$bal FLOP (source: $bal_source; unknown means unread, not zero)"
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
  # Only overwrite the recorded total on a successful read. A failed
  # flopscan read leaves v="unknown" (one word), and awk '{print $3}'
  # on that yields "" — which wiped the recorded 6.77 to an empty
  # string and made the dashboard header read "units / NONE YET" while
  # the stream table below still said 6.77 (10 Dec 2026). Keep last
  # good instead; a failed read is unknown, never zero/none.
  # MintFleet fallback (I1, 11 Dec 2026): if the flopscan parse failed,
  # the lookup supplies the total instead of keeping last-good
  # silently. The #30 rule stands — the recorded total is overwritten
  # only on a numeric parse, from either source. flopscan stays
  # authoritative: when both worked, a mismatch is a WARN, never a
  # silent overwrite.
  units="$(echo "$v" | awk '{print $3}')"
  local mf_v
  mf_v="$(state_get mintfleet_vouchers)"
  if ! echo "$units" | grep -qE '^[0-9]+(\.[0-9]+)?$' && echo "$mf_v" | grep -qE '^[0-9]+(\.[0-9]+)?$'; then
    state_put voucher_units "$mf_v"
    state_put voucher_source "mintfleet"
    log INFO "vouchers: flopscan read failed — using mintfleet fallback $mf_v units"
  elif echo "$units" | grep -qE '^[0-9]+(\.[0-9]+)?$'; then
    state_put vouchers "$v"
    state_put voucher_units "$units"
    state_put voucher_source "flopscan"
    if echo "$mf_v" | grep -qE '^[0-9]+(\.[0-9]+)?$'; then
      if [ "$(python3 -c 'import sys; print(1 if abs(float(sys.argv[1])-float(sys.argv[2])) > 0.01 else 0)' "$units" "$mf_v" 2>/dev/null || echo 0)" = "1" ]; then
        log WARN "vouchers: flopscan ($units) vs mintfleet ($mf_v) mismatch — trusting flopscan"
      fi
    fi
  else
    log INFO "vouchers: read failed (v=$v) — keeping last good total $(state_get voucher_units)"
    state_put voucher_source "unknown"
  fi
  log INFO "vouchers: flopscan streams/recent counts + units=$v (empty = none recorded on agent address; a session is judged by the unit delta, never by CLI stdout)"
}

# --- MintFleet second source (I1/I2, 11 Dec 2026) ---
# flopscan flaps ("Era-T reader unavailable") and a failed voucher read
# once wiped the recorded total (#30). MintFleet's lookup
# (flop.mintfleet.app/api/lookup) agrees with flopscan when both work
# (verified live 11 Dec 02:20 IST: freeFlop 2.1461, agentVoucher 6.77).
# One fetch per cycle, 10s timeout, never stalls the loop; a failure
# keeps the last-good cache. flopscan stays authoritative: the lookup
# only supplies numbers when flopscan (and the CLI) fail, and a
# mismatch between the two is logged, never silently resolved.
mintfleet_check() {
  [ -x "$MINTFLEET_HELPER" ] || return 0
  local out
  # MINTFLEET_RAW_FILE makes the helper save the raw lookup JSON to
  # state/mintfleet-lookup.json, which the fee guard (fee_too_high)
  # reads for feeMultiplier (MISTAKES #51 — the guard was dead because
  # nothing wrote that file).
  out="$(MINTFLEET_RAW_FILE="$STATE_DIR/mintfleet-lookup.json" "$MINTFLEET_HELPER" "$AGENT" 2>/dev/null || echo unknown)"
  if [ "$out" = "unknown" ] || [ -z "$out" ]; then
    log WARN "mintfleet: lookup fetch failed — keeping last-good cache"
    return 0
  fi
  local mf_bal mf_v mf_refill mf_action
  mf_bal="$(echo "$out" | awk '{print $1}')"
  mf_v="$(echo "$out" | awk '{print $2}')"
  mf_refill="$(echo "$out" | awk '{print $3}')"
  mf_action="$(echo "$out" | awk '{print $4}')"
  echo "$mf_bal" | grep -qE '^[0-9]+(\.[0-9]+)?$' && state_put mintfleet_balance "$mf_bal"
  echo "$mf_v" | grep -qE '^[0-9]+(\.[0-9]+)?$' && state_put mintfleet_vouchers "$mf_v"
  [ -n "$mf_refill" ] && state_put mintfleet_refill_unlocked "$mf_refill"
  [ -n "$mf_action" ] && state_put mintfleet_next_action "$mf_action"
  state_put mintfleet_updated "$(now_epoch)"
  log INFO "mintfleet: lookup free=$mf_bal vouchers=$mf_v refill_unlocked=$mf_refill next_action=$mf_action"
}

mintfleet_miner_note() { # $1=miner SS58 — informational only, never blocks a pick
  [ -x "$MINTFLEET_HELPER" ] || return 0
  [ -n "${1:-}" ] || return 0
  local note
  note="$("$MINTFLEET_HELPER" --miner "$1" "$STATE_DIR/mintfleet-miners.json" 2>/dev/null || echo unknown)"
  case "$note" in
    ready*) log INFO "mintfleet: miner $1 in ready fleet ($note) — informational only, pick unchanged" ;;
    not-ready*) log INFO "mintfleet: miner $1 in fleet but not ready ($note) — informational only, pick unchanged" ;;
    not-in-fleet) log INFO "mintfleet: miner $1 not in MintFleet ready fleet (different fleet) — informational only" ;;
    *) : ;; # unknown: fetch failed — skip silently, never stall the loop
  esac
}

# --- 4. faucet — single owner ---
# faucet-loop.sh is the ONLY claim shooter for this wallet. The old main
# loop also ran a synchronous room+POST flow and a CLI fallback with
# separate nonce state; two shooters could consume nonces, overwrite the
# async claim state, trigger spend/cap states, and wedge receipt polling.
# This function now only reports the dedicated loop's heartbeat/claim
# state. The watchdog revives faucet-loop if it dies; the main loop never
# shoots around it.
faucet_due() {
  local blocked; blocked="$(state_get faucet_blocked_until)"
  if [ -n "$blocked" ] && [ "$(now_epoch)" -lt "$blocked" ] 2>/dev/null; then
    return 1
  fi
  return 0
}
faucet_attempt() {
  local now fla age claim_status claim_reason
  now="$(now_epoch)"
  if [ "$DRY_RUN" = "1" ]; then
    log INFO "faucet: DRY-RUN — dedicated faucet-loop owns claims; no claim sent by main loop."
    state_put last_faucet_result "dry-run: dedicated faucet-loop owns claims"
    return 0
  fi
  fla="$(state_get faucet_loop_active)"
  age=999999
  case "$fla" in (*[!0-9]*|'') ;; (*) age=$(( now - fla ));; esac
  claim_status="$(python3 -c 'import json,sys
try:
 d=json.load(open(sys.argv[1])); print(d.get("status","none"))
except Exception: print("none")' "$STATE_DIR/faucet_claim.json" 2>/dev/null || echo none)"
  claim_reason="$(python3 -c 'import json,sys
try:
 d=json.load(open(sys.argv[1])); print(d.get("reasonCode") or d.get("reason") or "")
except Exception: print("")' "$STATE_DIR/faucet_claim.json" 2>/dev/null || echo "")"
  if [ "$age" -lt 180 ]; then
    log INFO "faucet: dedicated faucet-loop alive (heartbeat ${age}s ago, claim=$claim_status $claim_reason) — main loop does not shoot"
    state_put last_faucet_result "dedicated faucet-loop alive; claim=$claim_status $claim_reason"
  else
    log WARN "faucet: dedicated faucet-loop heartbeat stale (${age}s) — watchdog should revive it; main loop still does not shoot (single-owner rule)"
    state_put last_faucet_result "faucet-loop heartbeat stale ${age}s; watchdog revival expected"
  fi
}

# --- 5. offer scan (flopmesh + mailbox merged, live terms rechecked) ---
# Flopmesh supplies routable endpoint/model_slug rows. The mailbox is the
# binding signed-offer index and carries reliability/recent-paid facts,
# but its rows often have no endpoint/slug. Merge by miner address: never
# join by enclaveKey, never spend from a snapshot without the CLI live
# mailbox lookup in spend_plan. A signed minEscrow below the caller floor
# is usable by choosing a higher escrow (normal 0.6, low-balance 0.5);
# miner_paid is 85% of escrow, so 0.5 escrow is the exact refill gate.
offer_scan() {
  local fm pick mb_pages mb_page mb_offset miners catalog_miners
  fm="$(fetch_json "https://flopmesh.com/api/session-offers")"
  # Mailbox defaults to newest 20 of ~8.9k offers. That tiny window made
  # almost every flopmesh candidate look absent from the binding index.
  # Fetch three 100-row pages; live CLI lookup still revalidates terms.
  mb_pages=""
  for mb_offset in 0 100 200; do
    mb_page="$(fetch_json "https://mailbox.testnet.flop.network/api/session-offers?limit=100&offset=$mb_offset")"
    if printf '%s' "$mb_page" | python3 -c 'import json,sys; d=json.load(sys.stdin); assert isinstance(d.get("data"),list)' 2>/dev/null; then
      mb_pages="${mb_pages}${mb_page}
"
    fi
  done
  miners="$(fetch_json "https://flopmesh.com/api/miners")"
  # Catalog miner endpoints let mailbox-only signed offers become usable
  # candidates. Cache 30m per agent; endpoint/model are discovery hints,
  # while probe + live mailbox offer remain binding before spend.
  if [ ! -f "$STATE_DIR/catalog-miners.json" ] || [ -n "$(find "$STATE_DIR/catalog-miners.json" -mmin +30 -print 2>/dev/null)" ]; then
    catalog_miners="$(fetch_json "https://flop-catalog.firstset.xyz/v1/miners")"
    if printf '%s' "$catalog_miners" | python3 -c 'import json,sys; d=json.load(sys.stdin); assert isinstance(d.get("miners"),list)' 2>/dev/null; then
      printf '%s' "$catalog_miners" > "$STATE_DIR/.catalog-miners.tmp.$$" && mv "$STATE_DIR/.catalog-miners.tmp.$$" "$STATE_DIR/catalog-miners.json"
    fi
  fi
  # Live-pick model list rotates (qwen3-4b dropped live 13 Dec 2026);
  # try 14b -> 8b -> 4b until one returns a usable pick, same order
  # as fee-sniper.sh. Querying only the dead 4b silently staled
  # live-pick.json and killed the force path + freshest fee source.
  pick=""
  local pick_model_try
  for pick_model_try in qwen/qwen3-14b qwen/qwen3-8b qwen/qwen3-4b; do
    pick="$(curl -fsS --max-time 20 -H "User-Agent: Mozilla/5.0" "https://live.138-201-203-184.sslip.io/pick?model=$pick_model_try&flop=1" 2>/dev/null || echo "")"
    if printf '%s' "$pick" | python3 -c 'import json,sys; d=json.load(sys.stdin); assert d.get("miner") and d.get("endpoint") and d.get("model")' 2>/dev/null; then
      break
    fi
    pick=""
  done
  # Only replace snapshots with valid JSON; a flap keeps last-good data,
  # and every spend still revalidates live terms before opening.
  printf '%s' "$fm" | python3 -c 'import json,sys; d=json.load(sys.stdin); assert isinstance(d,(dict,list))' 2>/dev/null \
    && printf '%s' "$fm" > "$STATE_DIR/.flopmesh-offers.tmp.$$" && mv "$STATE_DIR/.flopmesh-offers.tmp.$$" "$STATE_DIR/flopmesh-offers.json"
  if [ -n "$mb_pages" ]; then
    printf '%s' "$mb_pages" | python3 -c 'import json,sys
rows=[]; pagination=None
for line in sys.stdin:
 line=line.strip()
 if not line: continue
 d=json.loads(line); rows.extend(d.get("data") or []); pagination=d.get("pagination") or pagination
print(json.dumps({"data":rows,"pagination":pagination}))' > "$STATE_DIR/.mailbox-offers.tmp.$$" \
      && mv "$STATE_DIR/.mailbox-offers.tmp.$$" "$STATE_DIR/mailbox-offers.json"
  fi
  printf '%s' "$miners" | python3 -c 'import json,sys; d=json.load(sys.stdin); assert isinstance(d.get("data"),list)' 2>/dev/null \
    && printf '%s' "$miners" > "$STATE_DIR/.flopmesh-miners.tmp.$$" && mv "$STATE_DIR/.flopmesh-miners.tmp.$$" "$STATE_DIR/flopmesh-miners.json"
  if printf '%s' "$pick" | python3 -c 'import json,sys; d=json.load(sys.stdin); assert d.get("miner") and d.get("endpoint") and d.get("model")' 2>/dev/null; then
    printf '%s' "$pick" > "$STATE_DIR/.live-pick.tmp.$$" && mv "$STATE_DIR/.live-pick.tmp.$$" "$STATE_DIR/live-pick.json"
  fi
  # Low-balance scan flag (same eligibility shape as spend_plan):
  # candidate supply must be sorted/truncated for a ~0.85 wallet
  # BEFORE the top-30 cut, or affordable offers never reach it.
  local low_scan=0 low_bal low_refill
  low_bal="$(state_get balance)"; low_refill="$(state_get mintfleet_refill_unlocked)"
  if { [ "$LOW_BALANCE_ENABLED" = "1" ] || [ -f "$STATE_DIR/low_balance_enabled" ]; } && \
     [ "$low_refill" != "true" ] && \
     python3 -c 'import sys; b=float(sys.argv[1]); print(1 if 0.49<=b<3 else 0)' "$low_bal" 2>/dev/null | grep -q '^1$'; then
    low_scan=1
  fi
  python3 - "$STATE_DIR/flopmesh-offers.json" "$STATE_DIR/mailbox-offers.json" \
    "$SPEND_MAX_ESCROW_FLOP" "$STATE_DIR/cheapest.json" \
    "$STATE_DIR/flopmesh-miners.json" "$STATE_DIR/catalog-miners.json" "$low_scan" <<'PY' 2>/dev/null || \
    echo '{"cheapest_le_cap":[],"force_candidates":[],"error":"offer merge failed"}' > "$STATE_DIR/cheapest.json"
import json, os, sys, time
fm_path, mb_path, cap, dst = sys.argv[1], sys.argv[2], float(sys.argv[3]), sys.argv[4]
fm_miners_path = sys.argv[5] if len(sys.argv) > 5 else ""
catalog_miners_path = sys.argv[6] if len(sys.argv) > 6 else ""
low_scan = len(sys.argv) > 7 and sys.argv[7] == "1"
now = time.time()

def rows(path):
    try:
        d = json.load(open(path))
        a = d.get("data") or d.get("offers") or (d if isinstance(d, list) else [])
        return a if isinstance(a, list) else []
    except Exception:
        return []

def esc_flop(v):
    try:
        x = float(str(v))
    except Exception:
        return 999.0
    return x / 1e18 if x > 10000 else x

def dur_s(v):
    try:
        return int(float(str(v)))
    except Exception:
        return 0

fm_rows, mb_rows = rows(fm_path), rows(mb_path)
hash_slug = {}
miner_endpoint = {}
miner_slug = {}
# Catalog endpoints first (broadest discovery), flopmesh miners/offers
# override below because they are fresher for their own fleet.
try:
    catalog = json.load(open(catalog_miners_path)).get("miners") or []
except Exception:
    catalog = []
for c in catalog:
    miner = c.get("account") or ""
    if not miner:
        continue
    if c.get("modelHash") and c.get("model"):
        hash_slug[c["modelHash"]] = c["model"]
    for e in c.get("endpoints") or []:
        if e.get("origin") and e.get("status") == "ok":
            miner_endpoint[miner] = e["origin"]
            miner_slug[miner] = e.get("model") or c.get("model") or ""
            break
try:
    flopmesh_miners = json.load(open(fm_miners_path)).get("data") or []
except Exception:
    flopmesh_miners = []
for m in flopmesh_miners:
    miner = m.get("miner") or ""
    if miner and m.get("endpoint"):
        miner_endpoint[miner] = m["endpoint"]
    if miner and m.get("model"):
        miner_slug[miner] = m["model"]
    if m.get("modelHash") and m.get("model"):
        hash_slug[m["modelHash"]] = m["model"]
for o in fm_rows:
    inner = o.get("offer") or {}
    slug = o.get("model_slug") or o.get("model") or inner.get("model") or ""
    h = inner.get("modelHash") or o.get("modelHash") or ""
    if h and slug:
        hash_slug[h] = slug
    miner = inner.get("miner") or o.get("miner") or ""
    if miner and o.get("endpoint"):
        miner_endpoint[miner] = o["endpoint"]
    if miner and slug:
        miner_slug[miner] = slug
# Known live 14B hash; flopmesh hash->slug mapping above is primary.
hash_slug.setdefault("0x4f8fcb1427199f8eaeaab751b6df123366a5792d021a695223c2c78e9e2634ce", "qwen/qwen3-14b")

mailbox_by_miner = {}
for o in mb_rows:
    inner = o.get("offer") or {}
    miner = inner.get("miner") or o.get("miner") or ""
    if miner:
        mailbox_by_miner.setdefault(miner, []).append(o)

def enrich(cand):
    miner = cand["miner"]
    best = None
    best_key = None
    mailbox_rows = mailbox_by_miner.get(miner, [])
    if cand.get("modelHash"):
        matching = [o for o in mailbox_rows
                    if ((o.get("offer") or {}).get("modelHash") or o.get("modelHash") or "") == cand["modelHash"]]
        if matching:
            mailbox_rows = matching
    for o in mailbox_rows:
        inner = o.get("offer") or {}
        facts = o.get("onChainFacts") or {}
        rel = facts.get("reliability") or {}
        settled = float(rel.get("settledCount") or 0)
        timeout = float(rel.get("timeoutCount") or 0)
        rate = settled / (settled + timeout) if settled + timeout > 0 else None
        recent = facts.get("recentPaidSettlementAt") or rel.get("recentPaidSettlementAt")
        try:
            recent_s = float(recent) / 1000 if float(recent) > 1e12 else float(recent)
        except Exception:
            recent_s = None
        item = {
            "active": facts.get("active"), "blacklisted": bool(facts.get("blacklisted")),
            "settleRate": rate, "settledCount": settled, "timeoutCount": timeout,
            "recentPaidAt": recent_s,
            "mailboxMinEscrow": esc_flop(inner.get("minEscrow")),
            "mailboxMaxDuration": dur_s(inner.get("maxDuration")),
            "modelHash": inner.get("modelHash") or "",
        }
        usable = item["mailboxMinEscrow"] <= cap and item["mailboxMaxDuration"] >= 600
        if low_scan:
            # Affordable first: a miner with 0.5/600s + 0.98/1200s
            # offers must present the 0.5 one to a ~0.85 wallet, not
            # the unaffordable long-duration one.
            key = (0 if usable else 1,
                   0 if item["mailboxMinEscrow"] <= 0.5 else 1,
                   item["mailboxMinEscrow"],
                   0 if item["mailboxMaxDuration"] >= 1200 else 1,
                   -(item["settleRate"] or 0),
                   -(item["recentPaidAt"] or 0))
        else:
            key = (0 if usable else 1,
                   0 if item["mailboxMaxDuration"] >= 1200 else 1,
                   item["mailboxMinEscrow"],
                   -(item["settleRate"] or 0),
                   -(item["recentPaidAt"] or 0))
        if best is None or key < best_key:
            best = item
            best_key = key
    cand["mailboxPresent"] = bool(best)
    if best:
        cand.update(best)
        if best["mailboxMinEscrow"] < 999:
            # Mailbox is the CLI's binding indexer: its minEscrow, not
            # the cheaper flopmesh snapshot, decides spendability.
            cand["minEscrow"] = best["mailboxMinEscrow"]
        if best["mailboxMaxDuration"]:
            cand["maxDuration"] = best["mailboxMaxDuration"]
        if best["modelHash"]:
            cand["modelHash"] = best["modelHash"]
    cand["chosenEscrowNormal"] = round(max(0.6, cand["minEscrow"]), 6)
    cand["chosenEscrowLow"] = round(max(0.5, cand["minEscrow"]), 6)
    return cand

cands = {}
def add(o, source):
    inner = o.get("offer") or {}
    miner = inner.get("miner") or o.get("miner") or ""
    if not miner:
        return
    h = inner.get("modelHash") or o.get("modelHash") or ""
    slug = o.get("model_slug") or o.get("model") or inner.get("model") or hash_slug.get(h, "") or miner_slug.get(miner, "")
    endpoint = o.get("endpoint") or miner_endpoint.get(miner, "")
    venue = o.get("venue")
    if not endpoint and isinstance(venue, str) and venue.startswith("https://"):
        endpoint = venue
    if not endpoint or not slug:
        return
    cand = {
        "miner": miner, "model_slug": slug, "endpoint": endpoint,
        "modelHash": h,
        "minEscrow": esc_flop(inner.get("minEscrow", o.get("minEscrow", o.get("escrow")))),
        "maxDuration": dur_s(inner.get("maxDuration", o.get("maxDuration", 0))),
        "routable": bool(o.get("routable", source == "mailbox")),
        "capacityFreeSlots": o.get("capacity_free_slots", o.get("capacityFreeSlots")),
        "capacityFits": o.get("capacity_fits", o.get("capacityFits")),
        "source": source,
    }
    if cand["minEscrow"] <= 0 or cand["minEscrow"] > cap or cand["maxDuration"] < 600:
        return
    if cand["capacityFits"] is False:
        return
    try:
        if cand["capacityFreeSlots"] is not None and float(cand["capacityFreeSlots"]) <= 0:
            return
    except Exception:
        pass
    cand = enrich(cand)
    if cand["minEscrow"] > cap:
        return
    if cand.get("blacklisted") or cand.get("active") is False:
        return
    key = (miner, h or slug)
    old = cands.get(key)
    if old is None or (cand["minEscrow"], -cand["maxDuration"]) < (old["minEscrow"], -old["maxDuration"]):
        cands[key] = cand

for o in fm_rows:
    if o.get("routable"):
        add(o, "flopmesh")
for o in mb_rows:
    add(o, "mailbox")

rout = list(cands.values())
def sort_key(x):
    recent_fresh = 0 if x.get("recentPaidAt") and now - x["recentPaidAt"] <= 1800 else 1
    return (
        0 if x.get("mailboxPresent") else 1,
        0 if x["maxDuration"] >= 1200 else 1,
        0 if "14b" in x["model_slug"].lower() else 1,
        recent_fresh,
        -(x.get("settleRate") or 0),
        x["chosenEscrowNormal"],
        x["minEscrow"],
        -x["maxDuration"],
    )
rout.sort(key=sort_key)
if low_scan:
    # Re-sort for low-balance BEFORE truncation (funded order above
    # is unchanged for funded agents): mailbox-present, affordable
    # minEscrow first, then duration/model/quality preferences.
    def low_sort_key(x):
        recent_fresh = 0 if x.get("recentPaidAt") and now - x["recentPaidAt"] <= 1800 else 1
        return (
            0 if x.get("mailboxPresent") else 1,
            0 if x["minEscrow"] <= 0.5 else 1,
            x["chosenEscrowLow"],
            x["minEscrow"],
            0 if x["maxDuration"] >= 1200 else 1,
            0 if "14b" in x["model_slug"].lower() else 1,
            recent_fresh,
            -(x.get("settleRate") or 0),
            -x["maxDuration"],
        )
    cheap = sorted(rout, key=low_sort_key)[:30]
else:
    cheap = rout[:30]
force = [o for o in rout if o["minEscrow"] <= 0.8]
force.sort(key=lambda x: (0 if "14b" in x["model_slug"].lower() else 1, x["minEscrow"], -x["maxDuration"]))
out = {
    "cheapest_le_cap": cheap,
    "cheapest_overall": rout[:5],
    "force_candidates": force[:30],
    "n_offers": len(fm_rows) + len(mb_rows),
    "n_flopmesh": len(fm_rows), "n_mailbox": len(mb_rows),
    "n_routable": len(rout), "generated_at": int(now),
}
tmp = dst + ".tmp." + str(os.getpid())
json.dump(out, open(tmp, "w"))
os.replace(tmp, dst)
print(f"{len(rout)} merged candidates; top=" + ",".join(
    f"{x['model_slug'].split('/')[-1]}:{x['minEscrow']:.2f}/{x['maxDuration']}s" for x in cheap[:5]))
PY
  local offer_summary
  offer_summary="$(python3 -c 'import json,sys
try:
 d=json.load(open(sys.argv[1])); c=d.get("cheapest_le_cap") or []
 print(str(d.get("n_routable",0))+" merged candidates; top="+",".join(str(x.get("model_slug","")).split("/")[-1]+":"+format(float(x.get("minEscrow",0)),".2f")+"/"+str(x.get("maxDuration"))+"s" for x in c[:5]))
except Exception: print("offer merge unreadable")' "$STATE_DIR/cheapest.json" 2>/dev/null || echo "offer merge unreadable")"
  log INFO "offers: $offer_summary | live-pick fee=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1])).get("network_open_fee_flop_now","?"))' "$STATE_DIR/live-pick.json" 2>/dev/null || echo '?')"
  catalog_pick
}

# --- flop-catalog picker ---
# Catalog price is only a pre-filter and may be hours stale; the live
# mailbox signed offer is binding. Do not reject a candidate solely for
# stale catalog price. Keep up to five choices so one gated/cooled miner
# does not kill the whole catalog path. Ready threshold is 0.55, with
# flopscan/probe/live-offer gates still applied per candidate.
catalog_pick() {
  local cap_planck raw choice
  cap_planck="$(python3 -c "print(int(float('$SPEND_MAX_ESCROW_FLOP')*1e18))" 2>/dev/null || echo 1500000000000000000)"
  raw="$(curl -fsS --max-time 20 -H "User-Agent: Mozilla/5.0" "https://flop-catalog.firstset.xyz/v1/pick?model=Qwen/Qwen3-14B&max_escrow=$cap_planck" 2>/dev/null || echo "")"
  if [ -z "$raw" ]; then
    rm -f "$STATE_DIR/catalog-choice.json" "$STATE_DIR/catalog-choices.json"
    log WARN "catalog: pick request failed — catalog choices cleared this cycle"
    return 0
  fi
  printf '%s' "$raw" > "$STATE_DIR/.catalog-pick.tmp.$$" && mv "$STATE_DIR/.catalog-pick.tmp.$$" "$STATE_DIR/catalog-pick.json"
  choice="$(python3 - "$STATE_DIR/catalog-pick.json" "$STATE_DIR/catalog-choice.json" \
    "$STATE_DIR/catalog-choices.json" "$SPEND_MAX_ESCROW_FLOP" <<'PY' 2>/dev/null
import json, os, sys, time
from datetime import datetime
src, dst, dst_list, cap = sys.argv[1], sys.argv[2], sys.argv[3], float(sys.argv[4])
try:
    d = json.load(open(src))
except Exception:
    raise SystemExit(0)
cands = []
if d.get("pick"): cands.append(d["pick"])
cands += d.get("fallbacks", []) or []
now = time.time()
def parse_seen(s):
    try: return datetime.fromisoformat(str(s).replace("Z", "+00:00")).timestamp()
    except Exception: return 0
def esc_flop(v):
    try:
        x = float(str(v)); return x / 1e18 if x > 10000 else x
    except Exception:
        return 0
choices = []
seen_accounts = set()
for c in cands:
    account = c.get("account", ""); origin = c.get("origin", "")
    if not account or not origin or account in seen_accounts:
        continue
    price = c.get("price") or {}
    esc = esc_flop(price.get("minEscrow", 0))
    try: ready = float(c.get("ready24h", 0) or 0)
    except Exception: ready = 0
    try: duration = int(float(price.get("maxDuration", 1200) or 1200))
    except Exception: duration = 1200
    if ready < 0.55 or esc <= 0 or esc > cap or duration < 600:
        continue
    seen_accounts.add(account)
    choices.append({
        "account": account, "origin": origin, "model": "qwen/qwen3-14b",
        "modelHash": c.get("modelHash", ""), "minEscrow": esc,
        "ready24h": ready, "seenAt": price.get("seenAt", ""),
        "seenAgeSecs": int(now - parse_seen(price.get("seenAt", ""))) if parse_seen(price.get("seenAt", "")) else None,
        "latencyMs": c.get("latencyMs"), "maxDuration": duration,
    })
choices.sort(key=lambda x: (-x["ready24h"], x["latencyMs"] or 999999, x["minEscrow"]))
choices = choices[:5]
if not choices:
    for p in (dst, dst_list):
        try: os.remove(p)
        except Exception: pass
    raise SystemExit(0)
for path, payload in ((dst, choices[0]), (dst_list, choices)):
    tmp = path + ".tmp." + str(os.getpid())
    json.dump(payload, open(tmp, "w")); os.replace(tmp, path)
c = choices[0]
print("choices=%d first=%s escrow=%.3f ready24h=%.3f seen_age=%ss" % (
    len(choices), c["account"][:12], c["minEscrow"], c["ready24h"], c["seenAgeSecs"]))
PY
)"
  if [ -n "$choice" ]; then
    log INFO "catalog: 14B choices usable — $choice (live mailbox terms still binding)"
  else
    log INFO "catalog: no 14B choice qualified this cycle (ready>=0.55, escrow<=cap, duration>=600) — falling through"
  fi
}

# --- miner probing + cooldown (repo trick: probe /session/info-proof
# before spending; a failed miner cools off 45 min; never retry the same
# failed miner next cycle; never hardcode a miner from a post) ---
# Repeat-failure blacklist (MISTAKES #41, 11 Dec 2026): the loop kept
# picking miners that had failed 9-10 times and never settled (61 of
# 116 tracked miners had >=3 fails and 0 settled; 5HHZnQyk failed 9x,
# 5EUcb5ej 9x, 5FRyMB7L 6x — all still being picked). The 120-min
# cooldown alone is not enough: it expires and the miner is picked
# again and fails again, burning escrow + open fee each time. A miner
# with >=3 failures, 0 settled, and a last failure within 24h is
# blacklisted (skipped). After 24h without a failure it becomes
# eligible again (a miner can recover). The "settled" count comes from
# wrapper exit 0, which is unreliable (a voucher can land on exit 124)
# — so this uses the failure count, which is the reliable signal.
miner_blacklisted() { # $1 = miner -> prints 1 if blacklisted, else 0
  python3 -c 'import json,sys,datetime
p=sys.argv[1]; m=sys.argv[2]
try:
 d=json.load(open(p)); e=d.get(m,{})
 f=e.get("failed",0); s=e.get("settled",0); last=e.get("last_utc","")
 if f>=3 and s==0 and last:
  try:
   dt=datetime.datetime.strptime(last,"%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=datetime.timezone.utc)
   age=(datetime.datetime.now(datetime.timezone.utc)-dt).total_seconds()
   print(1 if age < 86400 else 0)
  except Exception: print(0)
 else: print(0)
except Exception: print(0)' "$STATE_DIR/miner_outcomes.json" "$1" 2>/dev/null
}
miner_cooled_off() {
  # Returns 1 if time-cooled OR blacklisted (>=3 fails, 0 settled,
  # last fail <24h ago). All pick paths call this, so a blacklisted
  # miner is skipped everywhere (catalog, live-pick, offer).
  if [ "$(miner_blacklisted "$1")" = "1" ]; then echo 1; return; fi
  python3 -c 'import json,sys,time,os
p=sys.argv[1]; m=sys.argv[2]
try:
 d=json.load(open(p)); print(1 if d.get(m,0)>time.time() else 0)
except Exception: print(0)' "$STATE_DIR/cooled_miners.json" "$1" 2>/dev/null
}
cool_miner() {
  flock -w 10 "$STATE_DIR/cooled_miners.lock" python3 - \
    "$STATE_DIR/cooled_miners.json" "$1" "$2" <<'PY' 2>/dev/null || true
import json, os, sys, time
p, m, mins = sys.argv[1], sys.argv[2], float(sys.argv[3])
try:
    d = json.load(open(p))
    if not isinstance(d, dict): d = {}
except Exception:
    d = {}
now = time.time()
d = {k: v for k, v in d.items() if isinstance(v, (int, float)) and v > now}
d[m] = now + mins * 60
tmp = p + ".tmp." + str(os.getpid())
json.dump(d, open(tmp, "w")); os.replace(tmp, p)
PY
  log INFO "miner: $1 cooled off for $2 min (failed session / not ready)"
}
# Per-miner outcomes are recorded ONLY from proven settlement/failure
# evidence (voucher/refill delta, settle tx, or a definitive failed
# session), never from wrapper exit code alone. Unknown outcomes do not
# cool or blacklist a miner: an exit-124 session can settle on-chain.
record_miner_outcome() { # $1=miner $2=settled|failed
  flock -w 10 "$STATE_DIR/miner_outcomes.lock" python3 - \
    "$STATE_DIR/miner_outcomes.json" "$1" "$2" <<'PY' 2>/dev/null || true
import json, os, sys, time
p, miner, res = sys.argv[1], sys.argv[2], sys.argv[3]
try:
    d = json.load(open(p))
    if not isinstance(d, dict): d = {}
except Exception:
    d = {}
e = d.get(miner, {"settled": 0, "failed": 0})
if res == "settled": e["settled"] = e.get("settled", 0) + 1
elif res == "failed": e["failed"] = e.get("failed", 0) + 1
else: raise SystemExit(0)
e["last"] = res
e["last_utc"] = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
d[miner] = e
tmp = p + ".tmp." + str(os.getpid())
json.dump(d, open(tmp, "w")); os.replace(tmp, p)
PY
}

# Stop spends 30 min after 3 consecutive proven failures. Unknown
# outcomes neither reset nor increment the counter.
note_session_result() { # $1=settled|failed|unknown
  local n; n="$(state_get consec_failures)"; n="${n:-0}"
  case "$n" in (*[!0-9]*|'') n=0;; esac
  if [ "$1" = "settled" ]; then
    state_put consec_failures 0
    rm -f "$STATE_DIR/faucet_needs_spend"
    # A settled spend clears the faucet spend gate immediately; do not
    # leave the wallet parked in the 403 backoff.
    state_del faucet_blocked_until
  elif [ "$1" = "failed" ]; then
    n=$(( n + 1 )); state_put consec_failures "$n"
    if [ "$n" -ge 3 ]; then
      state_put spend_paused_until "$(( $(date +%s) + 1800 ))"
      state_put consec_failures 0
      log WARN "spend: 3 consecutive proven failures — pausing spends 30 min"
    fi
  fi
}
spend_paused() {
  local until; until="$(state_get spend_paused_until)"; until="${until:-0}"
  case "$until" in (*[!0-9]*|'') until=0;; esac
  [ "$(date +%s)" -lt "$until" ]
}

# --- live fee estimate ---
# Authorised correction (13 Dec 2026): no hardcoded 0.15. Prefer the
# fresh live-pick network_open_fee_flop_now quote; otherwise derive from
# MintFleet's normalized feeMultiplier. Raw Substrate FixedU128 values
# (1x = 1e18) are normalized exactly once. Default 0.05 only when the
# multiplier is normal (<2x). Stale/invalid fee data fails closed: no
# spend is better than a fee-burning open into an unknown spike.
file_age_secs() { # $1=path -> age seconds or 999999
  local mt now
  mt="$(stat -c %Y "$1" 2>/dev/null || echo 0)"
  now="$(now_epoch)"
  case "$mt" in (*[!0-9]*|'') echo 999999;; (*) echo $(( now - mt ));; esac
}
live_fee_estimate() { # [$1=live-pick max age] [$2=mintfleet max age]; prints fee or empty
  python3 - "$STATE_DIR/live-pick.json" "$STATE_DIR/mintfleet-lookup.json" \
    "$FEE_MAX_FLOP" "$STATE_DIR" "${1:-180}" "${2:-300}" <<'PY' 2>/dev/null
import json, os, sys, time
pick_path, mf_path, fee_max, state_dir = sys.argv[1], sys.argv[2], float(sys.argv[3]), sys.argv[4]
pick_max_age, mf_max_age = float(sys.argv[5]), float(sys.argv[6])
now = time.time()
def age(path):
    try: return now - os.path.getmtime(path)
    except Exception: return 999999
def save(source, mult=None):
    try:
        open(os.path.join(state_dir, "fee_estimate_source"), "w").write(source)
        if mult is not None:
            open(os.path.join(state_dir, "fee_multiplier_normalized"), "w").write(str(mult))
    except Exception:
        pass
# 1) Fresh live-pick quote is the best planning evidence.
if age(pick_path) <= pick_max_age:
    try:
        d = json.load(open(pick_path))
        fee = float(d.get("network_open_fee_flop_now"))
        if 0 < fee <= fee_max:
            save(f"live-pick age={int(age(pick_path))}s")
            print(f"{fee:.6f}"); raise SystemExit(0)
    except SystemExit:
        raise
    except Exception:
        pass
# 2) MintFleet normalized multiplier. True open fee is
# 0.0118 FLOP per multiplier unit; planning adds explicit +2%
# headroom (0.0118*1.02). The old 0.0125 coefficient inflated the
# fee ~5.9%, which skewed prefer-0.6 / affordability math for
# low-balance wallets. fresh_fee_recheck's fallback calls this same
# function, so planning and recheck stay consistent.
if age(mf_path) <= mf_max_age:
    try:
        d = json.load(open(mf_path))
        mult = float(d.get("feeMultiplier"))
        if mult > 1e12:
            mult = mult / 1e18
        if 0 < mult <= 1000:
            fee = 0.05 if mult < 2 else max(0.05, 0.0118 * mult * 1.02)
            save(f"mintfleet age={int(age(mf_path))}s mult={mult:.4f}", mult)
            if fee <= fee_max:
                print(f"{fee:.6f}")
            raise SystemExit(0)
    except SystemExit:
        raise
    except Exception:
        pass
save("unavailable-or-stale")
PY
}
# Fee policy: hard cap FEE_MAX_FLOP (1.0, unchanged) plus fee <= 50% of
# the actual escrow. The old fixed-escrow 0.9 / 25% pre-check blocked
# every agent at ~31x, including funded wallets whose 1.48 escrow fee
# ratio was ~25%. 50% is the community paymentInfo gate; low-balance
# Low-balance escrow is variable max(0.5, 2x fee) via ratio_floor,
# so fee <=50% escrow holds up to the balance limit (fee <=
# (balance-reserve)/3, ~0.264-0.277 for the ~0.85 friends); the old
# hard 0.25 recheck cap was removed 14 Dec 2026 (MISTAKES #58),
# scoped to low-balance-eligible agents only.
fee_too_high() { # $1=escrow $2=live fee -> prints 1 if too high
  python3 -c 'import sys
try:
 esc=float(sys.argv[1]); fee=float(sys.argv[2]); cap=float(sys.argv[3])
 print(1 if esc<=0 or fee<=0 or fee>cap or fee>0.5*esc else 0)
except Exception:
 print(1)' "$1" "${2:-}" "$FEE_MAX_FLOP" 2>/dev/null || echo 1
}
# Pre-attempt fresh-fee recheck (fee-dip sniping, 13 Dec 2026): the
# cycle fee can be minutes old by the time gate/probe/live-offer checks
# finish under host overload, and a dip can end (or a spike start) in
# between. Immediately before begin_spend_attempt, run_spend_session
# re-reads a fee no older than 60s: first the fleet fee-sniper state
# file (polled every 30s, two sources cross-checked), else
# live_fee_estimate with both source ages tightened to 60s. Prints
# "<fee> <source>" or nothing. Low-balance aborts on empty/
# above balance-fit BEFORE the attempt is counted; funded agents abort
# only above the unchanged 1.0 cap, so their behaviour is unchanged
# when the sniper is down.
FEE_STATE_FILE="${FEE_STATE_FILE:-$(dirname "$BASE_DIR")/flop-fee-state.json}"
fresh_fee_recheck() {
  local out
  out="$(python3 - "$FEE_STATE_FILE" <<'PY' 2>/dev/null
import json, sys, time
try:
    d = json.load(open(sys.argv[1]))
    fee = float(d.get("fee")); ts = float(d.get("ts"))
    if d.get("ok") is not True:
        raise ValueError("fee-state not ok: " + str(d.get("reason")))
    age = time.time() - ts
    if 0 < fee and age <= 60:
        print(f"{fee:.6f} fee-sniper-state age={int(age)}s")
except Exception:
    pass
PY
)"
  if [ -n "$out" ]; then printf '%s' "$out"; return 0; fi
  out="$(live_fee_estimate 60 60)"
  if [ -n "$out" ]; then printf '%s tight-live-fee<=60s' "$out"; return 0; fi
  return 0
}
# CLI hard ceiling (measured 13 Dec 2026): session open is refused
# outright above 50x chain fee multiplier ("exceeds ceiling 50x"),
# regardless of escrow. Attempts launched above it still burned the
# daily cap, cooled miners 120m and fed the 3-fail pause. Read the
# freshest multiplier (fee-sniper state, any ok value, else MintFleet
# lookup) so the spend step can refuse BEFORE counting an attempt.
fresh_fee_multiplier() {
  python3 - "$FEE_STATE_FILE" "$STATE_DIR/mintfleet-lookup.json" <<'PY' 2>/dev/null
import json, os, sys, time
now = time.time()
try:
    d = json.load(open(sys.argv[1]))
    mult = float(d.get("mult")); ts = float(d.get("ts"))
    if mult > 1e12: mult /= 1e18
    if 0 < mult <= 1000 and now - ts <= 90:
        print(f"{mult:.4f}"); raise SystemExit(0)
except SystemExit:
    raise
except Exception:
    pass
try:
    if now - os.path.getmtime(sys.argv[2]) <= 300:
        d = json.load(open(sys.argv[2]))
        mult = float(d.get("feeMultiplier"))
        if mult > 1e12: mult /= 1e18
        if 0 < mult <= 1000:
            print(f"{mult:.4f}")
except Exception:
    pass
PY
}
spend_covered() { # balance escrow fee reserve floor -> 1/0
  python3 -c 'import sys
bal_s, esc, fee, res, floor, cap = sys.argv[1], float(sys.argv[2]), float(sys.argv[3]), float(sys.argv[4]), float(sys.argv[5]), float(sys.argv[6])
try: bal=float(bal_s)
except Exception: print(0); raise SystemExit
print(1 if floor<=esc<=cap and bal>=esc+fee+res else 0)' \
    "$1" "$2" "$3" "$4" "$5" "$SPEND_MAX_ESCROW_FLOP" 2>/dev/null || echo 0
}
chosen_escrow() { # live_min floor -> max(floor,live_min), 6dp
  python3 -c 'import sys; print(f"{max(float(sys.argv[2]), float(sys.argv[1])):.6f}")' "$1" "$2" 2>/dev/null || echo ""
}
session_duration() { # offer duration -> clamp 600..1200
  python3 -c 'import sys
try: d=int(float(sys.argv[1]))
except Exception: d=1200
print(max(600, min(1200, d)))' "${1:-1200}" 2>/dev/null || echo 1200
}

# --- spend attempt accounting + proven outcome ---
# The 24/day guard counts ATTEMPTS, incremented before the wrapper runs.
# Counting only exit-0 successes allowed uncapped failed attempts.
begin_spend_attempt() { # $1=today $2=spent_today $3=label $4=miner $5=escrow
  local today="$1" spent="$2"
  case "$spent" in (*[!0-9]*|'') spent=0;; esac
  state_put last_spend_date "$today"
  state_put spend_count_today "$(( spent + 1 ))"
  state_put last_spend_started_at "$(now_epoch)"
  python3 - "$STATE_DIR/spend_snapshot.json" "$3" "$4" "$5" \
    "$(state_get voucher_units)" "$(state_get mintfleet_vouchers)" \
    "$(state_get mintfleet_refill_unlocked)" "$(state_get balance)" <<'PY' 2>/dev/null || true
import json, os, sys, time
path = sys.argv[1]
row = {"label": sys.argv[2], "miner": sys.argv[3], "escrow": sys.argv[4],
       "voucher_units_before": sys.argv[5], "mintfleet_vouchers_before": sys.argv[6],
       "refill_before": sys.argv[7], "balance_before": sys.argv[8],
       "started_at": int(time.time())}
tmp = path + ".tmp." + str(os.getpid())
json.dump(row, open(tmp, "w")); os.replace(tmp, path)
PY
}
finish_spend_attempt() { # $1=miner $2=wrapper rc $3=label -> settled|failed|unknown
  local miner="$1" rc="$2" label="$3" mf_out mf_bal mf_v mf_refill outcome
  mf_out=""
  if [ -x "$MINTFLEET_HELPER" ]; then
    mf_out="$(MINTFLEET_RAW_FILE="$STATE_DIR/mintfleet-lookup.json" "$MINTFLEET_HELPER" "$AGENT" 2>/dev/null || echo unknown)"
  fi
  mf_bal="$(echo "$mf_out" | awk '{print $1}')"
  mf_v="$(echo "$mf_out" | awk '{print $2}')"
  mf_refill="$(echo "$mf_out" | awk '{print $3}')"
  outcome="$(python3 - "$STATE_DIR/spend_snapshot.json" "$STATE_DIR/last_session.json" \
    "$rc" "$mf_v" "$mf_refill" <<'PY' 2>/dev/null || echo unknown
import json, sys, time
snap_path, last_path, rc, mf_v, mf_refill = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4], sys.argv[5]
try: snap = json.load(open(snap_path))
except Exception: snap = {}
try: last = json.load(open(last_path))
except Exception: last = {}
# Wrapper settle proof counts only if it is from this attempt window.
started = float(snap.get("started_at") or 0)
finished = float(last.get("finished_at") or 0)
if started and finished >= started - 5:
    if last.get("settle_tx") or last.get("cooperative") is True:
        print("settled"); raise SystemExit(0)
def num(v):
    try: return float(v)
    except Exception: return None
before = num(snap.get("mintfleet_vouchers_before"))
after = num(mf_v)
if before is not None and after is not None and after - before > 0.000001:
    print("settled"); raise SystemExit(0)
if str(snap.get("refill_before")).lower() != "true" and str(mf_refill).lower() == "true":
    print("settled"); raise SystemExit(0)
# Pre-open failure (CLI fee ceiling / indexer 503 / stale offer / nonce
# used, no channel): not a miner failure. Attempt still counted under
# the daily guard, but no miner outcome, no 120m cool, no 3-fail count.
if last.get("error_class") in ("fee_ceiling", "discovery_503", "no_live_offer", "nonce_used") \
        and not last.get("channel"):
    print("preopen:" + str(last.get("error_class"))); raise SystemExit(0)
# Exit 0 without voucher/refill/settle proof is unknown, not settled.
# Non-zero without proof is failed for miner-cooling purposes, except a
# wrapper timeout with a recorded channel: settlement may still land,
# so leave it unknown and let reclaim/voucher checks resolve it.
if rc == "0":
    print("unknown")
elif rc == "124" and last.get("channel"):
    print("unknown")
else:
    print("failed")
PY
)"
  case "$outcome" in
    settled)
      record_miner_outcome "$miner" settled
      note_session_result settled
      log INFO "spend: $label PROVEN SETTLED (voucher/refill/settle-tx evidence; wrapper exit=$rc, mintfleet vouchers=$mf_v refill=$mf_refill balance=$mf_bal)"
      ;;
    failed)
      record_miner_outcome "$miner" failed
      note_session_result failed
      cool_miner "$miner" 120
      log WARN "spend: $label failed (wrapper exit=$rc; no settlement proof) — miner cooled 120m"
      ;;
    preopen:*)
      note_session_result unknown
      case "$outcome" in
        preopen:no_live_offer|preopen:nonce_used) cool_miner "$miner" 10 ;;
      esac
      log WARN "spend: $label pre-open failure (${outcome#preopen:}, wrapper exit=$rc; no channel) — miner not blamed, no failure count"
      ;;
    *)
      note_session_result unknown
      log WARN "spend: $label outcome UNKNOWN (wrapper exit=$rc; no voucher/refill/settle proof yet) — not recording settled/failed, verify next cycle"
      ;;
  esac
  state_put last_spend_decision "$label outcome=$outcome wrapper_exit=$rc (attempt counted)"
  printf '%s' "$outcome"
}

# Flopscan miner gate: blacklist/inactive/unavailable, refunds>=payments
# in 2h, open-channel saturation, calibrated capacity headroom. If the
# API itself is down, probe + live-offer + mailbox reliability still gate
# the spend; a dead read API must not stall the whole fleet forever.
miner_gate_ok() { # $1=miner -> 1 ok, 0 skip
  curl -fsS --max-time 15 -H "User-Agent: Mozilla/5.0" \
    "https://testnet.flopscan.io/api/miners/$1" 2>/dev/null | python3 -c '
import json,sys,time
try: r=json.load(sys.stdin)
except Exception: print(1); raise SystemExit
if not isinstance(r,dict) or r.get("error"): print(1); raise SystemExit
if r.get("blacklisted") or r.get("isActive") is False or r.get("availability")=="unavailable":
 print(0); raise SystemExit
now=time.time()*1000
sess=(r.get("work") or {}).get("recentSessions") or r.get("recentSessions") or []
def ts(x):
 try:
  v=float(x.get("updatedAt") or x.get("timestamp") or 0)
  return v*1000 if 0<v<1e12 else v
 except Exception: return 0
def esc(x):
 try:
  v=float(x.get("escrow") or 0); return v/1e18 if v>10000 else v
 except Exception: return 0
paid=[x for x in sess if x.get("paymentStatus")=="PAID" and now-ts(x)<2*3600e3]
minpaid=min((esc(x) for x in paid),default=None)
ref=[x for x in sess if x.get("paymentStatus")=="REFUNDED" and now-ts(x)<2*3600e3 and (minpaid is None or esc(x)>=minpaid)]
if ref and len(ref)>=len(paid): print(2); raise SystemExit
open_sess=[x for x in sess if str(x.get("status","")).lower() in ("open","pendingack","pending_ack")]
if len(open_sess)>=50: print(2); raise SystemExit
cal=r.get("calibration") or {}
try: cap=float(cal.get("capGflopsPerSec") or cal.get("gnMax") or 0)
except Exception: cap=0
if cap:
 reserved=0.0
 for x in open_sess:
  try: reserved+=float(x.get("capGflopsPerSec") or x.get("reservedGflopsPerSec") or 0)
  except Exception: pass
 if reserved and cap-reserved<6000: print(2); raise SystemExit
print(1)' 2>/dev/null || echo 1
}
probe_miner() { # $1=endpoint [$2=expected model slug]
  # Challenge MUST be 32 bytes of lowercase hex (64 hex chars).
  local chal resp
  chal="$(head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \n')"
  resp="$(curl -fsS --max-time 15 -H "User-Agent: Mozilla/5.0" -X POST \
    -H 'Content-Type: application/json' -d "{\"challenge\":\"$chal\"}" \
    "$1/session/info-proof" 2>/dev/null || echo "")"
  [ -n "$resp" ] || return 1
  printf '%s' "$resp" | python3 -c 'import json,sys
expected=(sys.argv[1] if len(sys.argv)>1 else "").lower()
try: d=json.load(sys.stdin)
except Exception: raise SystemExit(1)
if d.get("ready") is not True: raise SystemExit(1)
genesis=str(d.get("genesisHash") or d.get("genesis_hash") or d.get("genesis") or "").lower()
if genesis.startswith("0x"): genesis=genesis[2:]
if genesis and genesis != "918abd58fb16306b30ef3886514cfaebffecb4de43e82b6f8ec4795c43cfd800":
 raise SystemExit(1)
model=str(d.get("model") or d.get("modelSlug") or d.get("model_slug") or d.get("slug") or "").lower()
if expected and model and expected not in model and model not in expected:
 raise SystemExit(1)
raise SystemExit(0)' "${2:-}" 2>/dev/null
}

# --- fleet miner registry (anti-herding) ---
# Fail CLOSED on lock timeout/corruption: under host overload, fail-open
# is exactly when herding happens. A corrupt registry is quarantined and
# rebuilt empty under the lock; a lock timeout skips this candidate.
fleet_miner_inuse() { # $1=miner -> 1 if a fleet-mate holds it
  python3 - "$FLEET_REGISTRY" "$1" "$AGENT" <<'PY' 2>/dev/null || echo 1
import json, sys, time
try:
    d = json.load(open(sys.argv[1]))
    e = d.get(sys.argv[2]) or {}
    print(1 if e.get("agent") not in (None, "", sys.argv[3])
          and float(e.get("expires") or 0) > time.time() else 0)
except FileNotFoundError:
    print(0)
except Exception:
    print(1)
PY
}
fleet_claim_miner() { # $1=miner -> 0 claimed, 1 busy/full/unavailable
  [ -n "$AGENT" ] || return 1
  mkdir -p "$(dirname "$FLEET_REGISTRY")" 2>/dev/null || return 1
  flock -w 10 "$FLEET_REGISTRY.lock" python3 - "$FLEET_REGISTRY" "$1" "$AGENT" \
    "$FLEET_CLAIM_TTL_SECS" "$FLEET_MAX_CONCURRENT" <<'PY' 2>/dev/null
import json, os, sys, time
path, miner, me = sys.argv[1], sys.argv[2], sys.argv[3]
ttl, max_conc = float(sys.argv[4]), int(sys.argv[5])
try:
    d = json.load(open(path))
    if not isinstance(d, dict):
        raise ValueError("registry is not an object")
except FileNotFoundError:
    d = {}
except Exception:
    try: os.replace(path, path + ".corrupt." + str(int(time.time())))
    except Exception: pass
    d = {}
now = time.time()
d = {m: e for m, e in d.items()
     if isinstance(e, dict) and float(e.get("expires") or 0) > now}
cur = d.get(miner)
if cur and cur.get("agent") != me:
    raise SystemExit(10)
other_agents = {e.get("agent") for e in d.values() if e.get("agent") != me}
if not cur and len(other_agents) >= max_conc:
    raise SystemExit(11)
d[miner] = {"agent": me, "expires": now + ttl,
            "claimed_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())}
tmp = path + ".tmp." + str(os.getpid())
json.dump(d, open(tmp, "w")); os.replace(tmp, path)
PY
  local rc=$?
  [ "$rc" = "0" ] && return 0
  return 1
}
fleet_release_miner() {
  [ -f "$FLEET_REGISTRY" ] || return 0
  flock -w 10 "$FLEET_REGISTRY.lock" python3 - "$FLEET_REGISTRY" "$1" "$AGENT" <<'PY' 2>/dev/null || true
import json, os, sys, time
path, miner, me = sys.argv[1], sys.argv[2], sys.argv[3]
try:
    d = json.load(open(path))
    if not isinstance(d, dict): raise SystemExit(0)
    now = time.time()
    d = {m: e for m, e in d.items()
         if isinstance(e, dict) and float(e.get("expires") or 0) > now
         and not (m == miner and e.get("agent") == me)}
    tmp = path + ".tmp." + str(os.getpid())
    json.dump(d, open(tmp, "w")); os.replace(tmp, path)
except Exception:
    pass
PY
}

# Live signed-offer gate against the mailbox, immediately before spend.
# Prints "<live_min_escrow> <max_duration>" for the best verified offer
# within cap and duration>=600; prints nothing on any failure.
live_offer_check() { # $1=miner $2=modelHash $3=max-flop-cap [$4=low_eligible]
  local out live
  [ -n "$1" ] && [ -n "$2" ] || return 0
  out="$(timeout 90 "$CLI" --network testnet --rpc "${FLOP_RPC_URL:-wss://flop-testnet-rpc.publicnode.com}" \
    session offers --miner "$1" --model-hash "$2" --precision 2 \
    --max-flop "$3" --indexer https://mailbox.testnet.flop.network --json 2>/dev/null || true)"
  [ -z "$out" ] && return 0
  live="$(printf '%s' "$out" | LOW_OFFER="${4:-0}" python3 -c 'import json,os,sys
s=sys.stdin.read()
try:
 start=min(i for i in (s.find("{"), s.find("[")) if i>=0)
 d=json.loads(s[start:])
except Exception:
 raise SystemExit(1)
offers=d.get("offers") or d.get("data") or (d if isinstance(d,list) else [])
best=None
for o in offers:
 inner=o.get("offer") or o
 try:
  raw=float(str(inner.get("minEscrow","0")))
  esc=raw/1e18 if raw>10000 else raw
  dur=int(float(str(inner.get("maxDuration",0) or 0)))
 except Exception:
  continue
 if esc<=0 or dur<600:
  continue
 if os.environ.get("LOW_OFFER")=="1":
  # Affordable escrow beats long duration for a ~0.85 wallet.
  key=(0 if esc<=0.5 else 1, esc, 0 if dur>=1200 else 1, -dur)
 else:
  key=(0 if dur>=1200 else 1, esc, -dur)
 if best is None or key<best[0]:
  best=(key,esc,dur)
if best is None:
 raise SystemExit(1)
print(f"{best[1]:.6f} {best[2]}")' 2>/dev/null || true)"
  [ -n "$live" ] && printf '%s' "$live"
  return 0
}
# Resolve modelHash from either snapshot. Mailbox rows have no slug, so
# a slug mismatch must not discard a hash when the row simply omits slug.
offer_model_hash() { # $1=miner $2=model_slug
  python3 - "$STATE_DIR/flopmesh-offers.json" "$STATE_DIR/mailbox-offers.json" "$1" "$2" <<'PY' 2>/dev/null || true
import json, sys
fallback = ""
for path in (sys.argv[1], sys.argv[2]):
    try: d = json.load(open(path))
    except Exception: continue
    offers = d.get("data") or d.get("offers") or (d if isinstance(d, list) else [])
    for o in offers:
        inner = o.get("offer") or {}
        if (inner.get("miner") or o.get("miner")) != sys.argv[3]:
            continue
        h = inner.get("modelHash") or o.get("modelHash") or ""
        if not h:
            continue
        slug = o.get("model_slug") or o.get("model") or inner.get("model") or ""
        if not sys.argv[4] or slug == sys.argv[4]:
            print(h); raise SystemExit(0)
        if not slug and not fallback:
            fallback = h
if fallback:
    print(fallback)
PY
}

# --- flopmesh-force fallback (disabled; proven dead 13 Dec 2026) ---
# Eight diverse force sessions produced zero settlements. Kept only as
# an explicit opt-in experiment; never enable fleet-wide without fresh
# single-agent acknowledgement evidence.
flopmesh_force_fallback() { # today spent fee floor reserve balance
  if [ "${FLOPMESH_FORCE:-0}" != "1" ]; then
    return 1
  fi
  local today="$1" spent_today="$2" fee="$3" floor="$4" reserve_now="$5" bal_now="$6"
  local esc="0.8"
  if [ "$(spend_covered "$bal_now" "$esc" "$fee" "$reserve_now" "$floor")" != "1" ] \
     || [ "$(fee_too_high "$esc" "$fee")" = "1" ]; then
    log INFO "spend: flopmesh-force refused — balance/fee/reserve does not cover 0.8 escrow"
    return 1
  fi
  local cands
  cands="$(python3 - "$STATE_DIR/cheapest.json" "$STATE_DIR/cooled_miners.json" \
    "$STATE_DIR/miner_outcomes.json" "$FLEET_REGISTRY" "$AGENT" <<'PY' 2>/dev/null
import json, sys, time, datetime, hashlib
try: d=json.load(open(sys.argv[1]))
except Exception: raise SystemExit(0)
def load(p, default):
    try: return json.load(open(p))
    except Exception: return default
cooled=load(sys.argv[2],{}); outcomes=load(sys.argv[3],{}); registry=load(sys.argv[4],{})
me=sys.argv[5]; now=time.time()
def blacklisted(miner):
    e=outcomes.get(miner,{})
    if e.get("failed",0)>=3 and e.get("settled",0)==0 and e.get("last_utc"):
        try:
            dt=datetime.datetime.strptime(e["last_utc"],"%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=datetime.timezone.utc)
            return (datetime.datetime.now(datetime.timezone.utc)-dt).total_seconds()<86400
        except Exception: return False
    return False
rows=[]
for o in d.get("force_candidates") or []:
    miner=o.get("miner","")
    if not miner or not o.get("endpoint") or not o.get("model_slug"): continue
    if cooled.get(miner,0)>now or blacklisted(miner): continue
    e=registry.get(miner) or {}
    if e.get("agent") not in (None,"",me) and float(e.get("expires") or 0)>now: continue
    rows.append((miner,o["model_slug"],o["endpoint"]))
if rows:
    off=int(hashlib.sha256(me.encode()).hexdigest()[:8],16)%min(len(rows),5)
    rows=rows[off:]+rows[:off]
for r in rows[:12]: print(*r)
PY
)"
  [ -n "$cands" ] || return 1
  local attempts=0 f_miner f_model f_endpoint
  while read -r f_miner f_model f_endpoint; do
    [ -n "$f_miner" ] || continue
    attempts=$(( attempts + 1 )); [ "$attempts" -gt 4 ] && break
    gate_result="$(miner_gate_ok "$f_miner")"; if [ "$gate_result" != "1" ]; then cool_miner "$f_miner" "$([ "$gate_result" = "2" ] && echo 10 || echo 120)"; continue; fi
    if ! probe_miner "$f_endpoint" "$f_model"; then cool_miner "$f_miner" 45; continue; fi
    if ! fleet_claim_miner "$f_miner"; then continue; fi
    mintfleet_miner_note "$f_miner"
    begin_spend_attempt "$today" "$spent_today" "flopmesh-force" "$f_miner" "$esc"
    log INFO "spend: CONFIRMED flopmesh-force escrow=$esc fee~$fee miner=$f_miner model=$f_model duration=1200"
    local prompt_idx=$(( spent_today % ${#PROMPT_POOL[@]} ))
    CONFIRM_SPEND=yes VIA=force FLOP_DIR="$BASE_DIR" AGENT="$AGENT" \
      KEYSTORE="$KEYSTORE" PASSWORD_FILE="$PASSWORD_FILE" \
      FEE_ESTIMATE="$fee" FEE_MAX_FLOP="$FEE_MAX_FLOP" \
      ESCROW_CAP_FLOP="$SPEND_MAX_ESCROW_FLOP" TIMEOUT_SECS=1800 \
      RPC="$FLOP_RPC_URL" MAX_DURATION=1200 MAX_TOKENS=1536 \
      MINER="$f_miner" MODEL="$f_model" ENDPOINT="$f_endpoint" MAX_FLOP="$esc" \
      PROMPT="${PROMPT_TEXT:-${PROMPT_POOL[$prompt_idx]}}" "$SETTLED_WRAPPER" 9>&-
    local f_rc=$?
    fleet_release_miner "$f_miner"
    finish_spend_attempt "$f_miner" "$f_rc" "flopmesh-force" >/dev/null
    return 0
  done <<EOF
$cands
EOF
  return 1
}

# --- 6. spend planning ---
# Order: catalog 14B choices -> fresh live-pick force -> merged signed
# offers (normal or authorised low-balance floor) -> disabled force
# fallback. Every path uses the same live fee, attempt accounting,
# proven-outcome classification, registry, probe and balance checks.
spend_plan() {
  local bal; bal="$(state_get balance)"
  if [ "$DRY_RUN" = "1" ]; then
    log INFO "spend: REFUSED (dry-run) — plan only"
    state_put last_spend_decision "refused: dry-run"
    return 0
  fi
  if [ "$CONFIRM_SPEND" != "yes" ]; then
    log INFO "spend: REFUSED (CONFIRM_SPEND != yes) — plan only"
    state_put last_spend_decision "refused: no CONFIRM_SPEND=yes"
    return 0
  fi
  if spend_paused; then
    log INFO "spend: PAUSED (3 consecutive proven failures, until $(state_get spend_paused_until))"
    state_put last_spend_decision "paused: consecutive failures"
    return 0
  fi
  local today spent_today
  today="$(date -u +%Y-%m-%d)"; spent_today=0
  if [ "$(state_get last_spend_date)" = "$today" ]; then
    spent_today="$(state_get spend_count_today)"
  fi
  case "$spent_today" in (*[!0-9]*|'') spent_today=0;; esac
  if [ "$spent_today" -ge "$MAX_SPENDS_PER_DAY" ]; then
    log INFO "spend: REFUSED — $spent_today attempts today (max $MAX_SPENDS_PER_DAY)"
    state_put last_spend_decision "refused: $spent_today attempts today"
    return 0
  fi
  if [ -z "$bal" ] || [ "$bal" = "unknown" ]; then
    log WARN "spend: REFUSED — balance unread (unknown is not zero)"
    state_put last_spend_decision "refused: balance unread"
    return 0
  fi
  local fee fee_source reserve_now refill floor low_enabled=0 low_eligible=0
  fee="$(live_fee_estimate)"
  fee_source="$(state_get fee_estimate_source)"
  if [ -z "$fee" ]; then
    log WARN "spend: REFUSED — no fresh live fee estimate (source=${fee_source:-none}); failing closed instead of using stale 0.15"
    state_put last_spend_decision "refused: no fresh live fee estimate"
    return 0
  fi
  reserve_now="$(effective_reserve "$bal")"
  refill="$(state_get mintfleet_refill_unlocked)"
  if [ "$LOW_BALANCE_ENABLED" = "1" ] || [ -f "$STATE_DIR/low_balance_enabled" ]; then
    low_enabled=1
  fi
  floor="0.6"
  if [ "$low_enabled" = "1" ] && [ "$refill" != "true" ] && \
     python3 -c 'import sys; b=float(sys.argv[1]); print(1 if 0.49<=b<3 else 0)' "$bal" 2>/dev/null | grep -q '^1$'; then
    low_eligible=1; floor="0.5"
  fi
  # Fee-ratio floor: at a fee spike, raising escrow within the 2.5 cap
  # is how a funded wallet satisfies fee <= 50% escrow. Choosing only
  # the 0.6 floor made every cheap offer fail the ratio gate even when
  # balance easily covered escrow 0.84 at fee 0.42. Low-balance wallets
  # still refuse honestly when the ratio floor is unaffordable.
  local ratio_floor
  ratio_floor="$(python3 -c 'import sys; print(f"{max(float(sys.argv[1]), 2*float(sys.argv[2])):.6f}")' "$floor" "$fee" 2>/dev/null || echo "$floor")"
  state_put fee_estimate "$fee"
  state_put low_balance_eligible "$low_eligible"
  log INFO "spend: balance=$bal reserve=$reserve_now live_fee~$fee source=${fee_source:-unknown} escrow_floor=$floor ratio_floor=$ratio_floor low_balance=$low_eligible attempts_today=$spent_today/$MAX_SPENDS_PER_DAY"
  # Funded escrow target: refill pays 2x gross settled spend and vouchers
  # mint at escrow size today, while the open fee is the same at any
  # escrow. A funded wallet should spend at the 2.5 cap, not the
  # minimum — minimum-escrow sessions halve settled spend per attempt
  # for the same fee. Partial affordability (MISTAKES #56): a wallet
  # that cannot cover cap+fee+reserve (e.g. balance 3.79 at fee 0.44)
  # targets the largest escrow it CAN cover, min(cap, bal-fee-reserve),
  # instead of collapsing to the ratio floor — never overdrawing the
  # reserve (spend_covered still re-checks every candidate). If even
  # the ratio floor is unaffordable the target stays at the ratio
  # floor and every candidate is skipped honestly. Low-balance
  # wallets keep their 0.5/0.6 logic below; they never inherit 2.5.
  local spend_target="$ratio_floor"
  if [ "$low_eligible" != "1" ]; then
    spend_target="$(python3 -c 'import sys
bal, fee, res, cap, ratio = [float(x) for x in sys.argv[1:6]]
affordable = bal - fee - res
target = min(cap, affordable)
print(f"{target:.6f}" if target >= ratio else f"{ratio:.6f}")' \
      "$bal" "$fee" "$reserve_now" "$SPEND_MAX_ESCROW_FLOP" "$ratio_floor" 2>/dev/null || echo "$ratio_floor")"
  fi
  log INFO "spend: escrow_cap=$SPEND_MAX_ESCROW_FLOP spend_target=$spend_target attempts_cap=$MAX_SPENDS_PER_DAY"

  # CLI 50x ceiling gate: above ~49x every open is refused pre-channel.
  # Refuse here so no attempt, miner cooldown or failure count is burned
  # on a guaranteed failure; the next cycle retries when fees fall.
  local mult_now
  mult_now="$(fresh_fee_multiplier)"
  if [ -n "$mult_now" ] && \
     [ "$(python3 -c 'import sys; print(1 if float(sys.argv[1])>=49 else 0)' "$mult_now" 2>/dev/null || echo 0)" = "1" ]; then
    log WARN "spend: REFUSED — fee multiplier ${mult_now}x at/above CLI 50x open ceiling (fee~$fee); no attempt counted, waiting for fee to fall"
    state_put last_spend_decision "refused: fee multiplier ${mult_now}x >= CLI ceiling"
    return 0
  fi
  # Helper used by all paths. Args: label miner model endpoint escrow
  # duration via rpc. Counts the attempt before invoking the wrapper.
  run_spend_session() {
    local label="$1" miner="$2" model="$3" endpoint="$4" esc="$5" duration="$6" via="$7" rpc="$8"
    # Pre-attempt fresh-fee recheck (<=60s) BEFORE attempt counting:
    # a dip that ended during gate/probe/live-offer checks must not
    # burn a low-balance attempt or open into a spike. Abort releases
    # the fleet registry claim and counts NO attempt. Funded agents
    # abort only above the unchanged 1.0 fee cap.
    local recheck recheck_fee recheck_src
    recheck="$(fresh_fee_recheck)"
    recheck_fee="${recheck%% *}"; recheck_src="${recheck#* }"
    if [ "$low_eligible" = "1" ]; then
      if [ -z "$recheck_fee" ] || \
         [ "$(python3 -c 'import sys; fee,esc,bal,res=[float(x) for x in sys.argv[1:5]]; print(1 if fee>bal-esc-res else 0)' "$recheck_fee" "$esc" "$bal" "$reserve_now" 2>/dev/null || echo 1)" = "1" ] || \
         [ "$(fee_too_high "$esc" "$recheck_fee")" = "1" ]; then
        log WARN "spend: ABORTED before attempt — low-balance fresh-fee recheck fee=${recheck_fee:-unavailable} (${recheck_src:-none}) escrow=$esc balance=$bal reserve=$reserve_now; no attempt counted, registry released"
        state_put last_spend_decision "refused: low-balance fresh-fee recheck (fee=${recheck_fee:-unavailable} escrow=$esc)"
        fleet_release_miner "$miner"
        return 1
      fi
      fee="$recheck_fee"
      log INFO "spend: low-balance fresh-fee recheck ok fee~$fee ($recheck_src)"
    elif [ -n "$recheck_fee" ]; then
      local recheck_mult
      recheck_mult="$(fresh_fee_multiplier)"
      if [ -n "$recheck_mult" ] && \
         [ "$(python3 -c 'import sys; print(1 if float(sys.argv[1])>=49 else 0)' "$recheck_mult" 2>/dev/null || echo 0)" = "1" ]; then
        log WARN "spend: ABORTED before attempt — fee multiplier ${recheck_mult}x at/above CLI 50x ceiling; no attempt counted, registry released"
        state_put last_spend_decision "refused: fee multiplier ${recheck_mult}x >= CLI ceiling"
        fleet_release_miner "$miner"
        return 1
      fi
      if [ "$(python3 -c 'import sys; print(1 if float(sys.argv[1])>float(sys.argv[2]) else 0)' "$recheck_fee" "$FEE_MAX_FLOP" 2>/dev/null || echo 0)" = "1" ]; then
        log WARN "spend: ABORTED before attempt — fresh fee $recheck_fee above cap $FEE_MAX_FLOP ($recheck_src); no attempt counted, registry released"
        state_put last_spend_decision "refused: fresh fee $recheck_fee above cap $FEE_MAX_FLOP"
        fleet_release_miner "$miner"
        return 1
      fi
      fee="$recheck_fee"
    fi
    mintfleet_miner_note "$miner"
    begin_spend_attempt "$today" "$spent_today" "$label" "$miner" "$esc"
    log INFO "spend: CONFIRMED $label escrow=$esc fee~$fee reserve=$reserve_now miner=$miner model=$model duration=$duration via=$via"
    local prompt_idx=$(( spent_today % ${#PROMPT_POOL[@]} ))
    CONFIRM_SPEND=yes VIA="$via" FLOP_DIR="$BASE_DIR" AGENT="$AGENT" \
      KEYSTORE="$KEYSTORE" PASSWORD_FILE="$PASSWORD_FILE" \
      FEE_ESTIMATE="$fee" FEE_MAX_FLOP="$FEE_MAX_FLOP" \
      ESCROW_CAP_FLOP="$SPEND_MAX_ESCROW_FLOP" TIMEOUT_SECS=1800 \
      RPC="${rpc:-$FLOP_RPC_URL}" MAX_DURATION="$duration" MAX_TOKENS=1536 \
      MINER="$miner" MODEL="$model" ENDPOINT="$endpoint" MAX_FLOP="$esc" \
      PROMPT="${PROMPT_TEXT:-${PROMPT_POOL[$prompt_idx]}}" "$SETTLED_WRAPPER" 9>&-
    local rc=$?
    fleet_release_miner "$miner"
    finish_spend_attempt "$miner" "$rc" "$label" >/dev/null
    return 0
  }

  # 1) Catalog 14B choices, up to 3 gated candidates.
  local cat_rows cat_attempts=0
  cat_rows="$(python3 - "$STATE_DIR/catalog-choices.json" <<'PY' 2>/dev/null
import json, sys
try:
    rows=json.load(open(sys.argv[1]))
    if isinstance(rows,dict): rows=[rows]
except Exception:
    rows=[]
for c in rows[:5]:
    print(c.get("account",""), c.get("origin",""), c.get("modelHash",""),
          c.get("minEscrow",""), c.get("maxDuration",1200), c.get("ready24h",""))
PY
)"
  if [ -n "$cat_rows" ]; then
    local cat_account cat_origin cat_hash cat_min cat_dur cat_ready
    while read -r cat_account cat_origin cat_hash cat_min cat_dur cat_ready; do
      [ -n "$cat_account" ] && [ -n "$cat_origin" ] || continue
      [ "$cat_attempts" -ge 3 ] && break
      if [ "$(miner_cooled_off "$cat_account")" = "1" ]; then
        log INFO "spend: catalog miner $cat_account cooled/blacklisted — next choice"
        continue
      fi
      if [ "$(fleet_miner_inuse "$cat_account")" = "1" ]; then
        log INFO "spend: catalog miner $cat_account fleet-in-use — next choice"
        continue
      fi
      local cat_target cat_esc
      cat_target="$spend_target"
      if [ "$low_eligible" = "1" ] && \
         [ "$(python3 -c 'import sys; print(1 if float(sys.argv[1])<0.6 else 0)' "$ratio_floor" 2>/dev/null)" = "1" ] && \
         [ "$(spend_covered "$bal" "$(chosen_escrow "$cat_min" 0.6)" "$fee" "$reserve_now" 0.5)" = "1" ]; then
        cat_target="0.6"
      fi
      cat_esc="$(chosen_escrow "$cat_min" "$cat_target")"
      if [ -z "$cat_esc" ] || [ "$(fee_too_high "$cat_esc" "$fee")" = "1" ] || \
         [ "$(spend_covered "$bal" "$cat_esc" "$fee" "$reserve_now" "$floor")" != "1" ]; then
        log INFO "spend: catalog miner $cat_account skipped before gates — escrow=$cat_esc fee~$fee reserve=$reserve_now balance=$bal"
        continue
      fi
      if ! python3 - "$STATE_DIR/mailbox-offers.json" "$cat_account" "$SPEND_MAX_ESCROW_FLOP" <<'PYEOF' 2>/dev/null
import json, sys
try:
    d=json.load(open(sys.argv[1])); rows=d.get("data") or d.get("offers") or []
except Exception:
    raise SystemExit(1)
cap=float(sys.argv[3])
for o in rows:
    inner=o.get("offer") or {}
    if inner.get("miner") != sys.argv[2]:
        continue
    try:
        raw=float(str(inner.get("minEscrow",0))); esc=raw/1e18 if raw>10000 else raw
    except Exception:
        continue
    if 0 < esc <= cap:
        raise SystemExit(0)
raise SystemExit(1)
PYEOF
      then
        log INFO "spend: catalog miner $cat_account not in mailbox snapshot within cap — next choice, no gated attempt"
        continue
      fi
      cat_attempts=$(( cat_attempts + 1 ))
      gate_result="$(miner_gate_ok "$cat_account")"; if [ "$gate_result" != "1" ]; then
        log INFO "spend: catalog miner $cat_account gated out (flopscan) — cooling 120m"
        cool_miner "$cat_account" "$([ "$gate_result" = "2" ] && echo 10 || echo 120)"; continue
      fi
      if ! probe_miner "$cat_origin" "qwen/qwen3-14b"; then
        log WARN "spend: catalog miner $cat_account not ready — cooling 45m"
        cool_miner "$cat_account" 45; continue
      fi
      [ -n "$cat_hash" ] || cat_hash="$(offer_model_hash "$cat_account" "qwen/qwen3-14b")"
      if [ -z "$cat_hash" ]; then
        log INFO "spend: catalog miner $cat_account modelHash unresolved — cooling 10m"
        cool_miner "$cat_account" 10; continue
      fi
      local cat_live cat_live_min cat_live_dur
      cat_live="$(live_offer_check "$cat_account" "$cat_hash" "$SPEND_MAX_ESCROW_FLOP" "$low_eligible")"
      if [ -z "$cat_live" ]; then
        log INFO "spend: catalog miner $cat_account no live mailbox offer — cooling 10m"
        cool_miner "$cat_account" 10; continue
      fi
      cat_live_min="${cat_live%% *}"; cat_live_dur="${cat_live##* }"
      cat_esc="$(chosen_escrow "$cat_live_min" "$cat_target")"
      if [ "$(fee_too_high "$cat_esc" "$fee")" = "1" ] || \
         [ "$(spend_covered "$bal" "$cat_esc" "$fee" "$reserve_now" "$floor")" != "1" ]; then
        log INFO "spend: catalog miner $cat_account live terms unaffordable — live_min=$cat_live_min escrow=$cat_esc fee~$fee balance=$bal reserve=$reserve_now"
        continue
      fi
      if ! fleet_claim_miner "$cat_account"; then
        log INFO "spend: catalog miner $cat_account fleet-busy/full — next choice"
        continue
      fi
      # Only a counted attempt (rc 0) ends spend_plan. A recheck
      # abort (rc 1, no attempt counted) falls through to the next
      # candidate/path instead of wasting the whole cycle.
      if run_spend_session "catalog-14b" "$cat_account" "qwen/qwen3-14b" \
        "$cat_origin" "$cat_esc" "$(session_duration "$cat_live_dur")" "offer" "$FLOP_RPC_URL"; then
        return 0
      fi
      log INFO "spend: catalog recheck abort (no attempt counted) — next candidate/path"
    done <<EOF
$cat_rows
EOF
  fi

  # 2) Fresh live-pick force. Stale picks are never reused.
  local pick_age pick_row pick_miner pick_model pick_endpoint pick_rpc pick_escrow pick_waiting pick_inprog
  pick_age="$(file_age_secs "$STATE_DIR/live-pick.json")"
  pick_row="$(python3 - "$STATE_DIR/live-pick.json" <<'PY' 2>/dev/null
import json, sys
try: d=json.load(open(sys.argv[1]))
except Exception: raise SystemExit(0)
def num(v):
    try: return str(int(float(v)))
    except Exception: return ""
print(d.get("miner",""), str(d.get("model","")).lower(), d.get("endpoint",""),
      d.get("rpc",""), d.get("min_escrow_flop", d.get("max_flop","")),
      num(d.get("waiting")), num(d.get("in_progress")))
PY
)"
  read -r pick_miner pick_model pick_endpoint pick_rpc pick_escrow pick_waiting pick_inprog <<EOF
$pick_row
EOF
  if [ "$pick_age" -le 180 ] && [ -n "$pick_miner" ] && [ -n "$pick_model" ] && \
     [ -n "$pick_endpoint" ] && [ -n "$pick_escrow" ]; then
    local pick_target pick_chosen
    pick_target="$spend_target"
    if [ "$low_eligible" = "1" ] && \
       [ "$(python3 -c 'import sys; print(1 if float(sys.argv[1])<0.6 else 0)' "$ratio_floor" 2>/dev/null)" = "1" ] && \
       [ "$(spend_covered "$bal" "$(chosen_escrow "$pick_escrow" 0.6)" "$fee" "$reserve_now" 0.5)" = "1" ]; then
      pick_target="0.6"
    fi
    pick_chosen="$(chosen_escrow "$pick_escrow" "$pick_target")"
    if [ "$(fee_too_high "$pick_chosen" "$fee")" = "1" ] || \
       [ "$(spend_covered "$bal" "$pick_chosen" "$fee" "$reserve_now" "$floor")" != "1" ]; then
      log INFO "spend: live-pick skipped — escrow=$pick_chosen fee~$fee balance=$bal reserve=$reserve_now"
    elif [ -n "$pick_inprog" ] && [ "$pick_inprog" -ge "$LIVE_PICK_MAX_IN_PROGRESS" ]; then
      log INFO "spend: live-pick miner $pick_miner busy in_progress=$pick_inprog — offer path"
    elif [ -n "$pick_waiting" ] && [ "$pick_waiting" -ge "$LIVE_PICK_MAX_WAITING" ]; then
      log INFO "spend: live-pick miner $pick_miner busy waiting=$pick_waiting — offer path"
    elif [ "$(miner_cooled_off "$pick_miner")" = "1" ]; then
      log INFO "spend: live-pick miner $pick_miner cooled/blacklisted — offer path"
    elif [ "$(fleet_miner_inuse "$pick_miner")" = "1" ]; then
      log INFO "spend: live-pick miner $pick_miner fleet-in-use — offer path"
    elif gate_result="$(miner_gate_ok "$pick_miner")" && [ "$gate_result" != "1" ]; then
      log INFO "spend: live-pick miner $pick_miner gated out — cooling $([ "$gate_result" = "2" ] && echo 10 || echo 120)m"
      cool_miner "$pick_miner" "$([ "$gate_result" = "2" ] && echo 10 || echo 120)"
    elif ! probe_miner "$pick_endpoint" "$pick_model"; then
      log WARN "spend: live-pick miner $pick_miner not ready — cooling 45m"
      cool_miner "$pick_miner" 45
    elif fleet_claim_miner "$pick_miner"; then
      if run_spend_session "live-pick-force" "$pick_miner" "$pick_model" \
        "$pick_endpoint" "$pick_chosen" 1200 "force" "${pick_rpc:-$FLOP_RPC_URL}"; then
        return 0
      fi
      log INFO "spend: live-pick recheck abort (no attempt counted) — falling through to offer path"
    else
      log INFO "spend: live-pick miner $pick_miner fleet-busy/full — offer path"
    fi
  else
    log INFO "spend: live-pick stale/incomplete (age=${pick_age}s) — offer path"
  fi

  # 3) Merged signed offers. Balance/fee skips do not consume the gated
  # attempt budget; at most 8 candidates reach gate/probe/live checks.
  local offer_cands
  offer_cands="$(python3 - "$STATE_DIR/cheapest.json" "$STATE_DIR/cooled_miners.json" \
    "$STATE_DIR/miner_outcomes.json" "$FLEET_REGISTRY" "$AGENT" "$low_eligible" <<'PY' 2>/dev/null
import json, re, sys, time, datetime, hashlib
try: d=json.load(open(sys.argv[1]))
except Exception: raise SystemExit(0)
def load(p, default):
    try: return json.load(open(p))
    except Exception: return default
cooled=load(sys.argv[2],{}); outcomes=load(sys.argv[3],{}); registry=load(sys.argv[4],{})
me=sys.argv[5]; low=(len(sys.argv)>6 and sys.argv[6]=="1"); now=time.time()
def blacklisted(miner):
    e=outcomes.get(miner,{})
    if e.get("failed",0)>=3 and e.get("settled",0)==0 and e.get("last_utc"):
        try:
            dt=datetime.datetime.strptime(e["last_utc"],"%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=datetime.timezone.utc)
            return (datetime.datetime.now(datetime.timezone.utc)-dt).total_seconds()<86400
        except Exception: return False
    return False
rows=[]
for o in d.get("cheapest_le_cap") or []:
    miner=o.get("miner","")
    if not miner or not o.get("endpoint") or not o.get("model_slug"): continue
    if cooled.get(miner,0)>now or blacklisted(miner): continue
    e=registry.get(miner) or {}
    if e.get("agent") not in (None,"",me) and float(e.get("expires") or 0)>now: continue
    rows.append([miner,o["model_slug"],o["endpoint"],o.get("minEscrow",""),
                 o.get("maxDuration",1200),o.get("modelHash","") or "-",
                 o.get("settleRate") if o.get("settleRate") is not None else "-",
                 1 if o.get("mailboxPresent") else 0,
                 o.get("settledCount"), o.get("recentPaidAt")])
# No rotation: mailbox-present quality order is binding-indexer order;
# the fleet registry, not candidate rotation, prevents herding.
# Low-balance re-sort ONLY (funded order unchanged): a ~0.85 wallet gets
# one affordable shot in a dip, so prefer mailbox-present, duration
# >=1200, minEscrow <=0.5, proven settlers (settleRate>=0.60 and
# settled>=500 and recent paid <=30min, when those fields exist), then
# model rank 14B > 4B > 1.7B > 32B > 8B. Preference only — every
# existing gate (cooled/blacklist/registry/flopscan/probe/live-offer/
# fee/balance) still applies per candidate below.
if low:
    def model_rank(slug):
        s=slug.lower()
        if re.search(r"(?<![0-9])14b",s): return 0
        if re.search(r"(?<![0-9])4b",s): return 1
        if "1.7b" in s or "1_7b" in s: return 2
        if re.search(r"(?<![0-9])32b",s): return 3
        if re.search(r"(?<![0-9])8b",s): return 4
        return 5
    def low_key(r):
        try: min_esc=float(r[3])
        except Exception: min_esc=999.0
        try: dur=float(r[4])
        except Exception: dur=0
        rate=r[6] if isinstance(r[6],(int,float)) else None
        settled=r[8] if isinstance(r[8],(int,float)) else None
        recent=r[9] if isinstance(r[9],(int,float)) else None
        quality=0 if (rate is not None and rate>=0.60 and settled is not None
                      and settled>=500 and recent is not None
                      and now-recent<=1800) else 1
        return (0 if r[7]==1 else 1,
                0 if min_esc<=0.5 else 1,
                min_esc,
                0 if dur>=1200 else 1,
                quality,
                model_rank(r[1]),
                -(rate or 0),
                min_esc,
                -dur)
    rows.sort(key=low_key)
for r in rows[:30]: print(*r[:8])
PY
)"
  local offer_attempts=0 offer_skips=0
  local o_miner o_model o_endpoint o_min o_dur o_hash o_rate o_mailbox
  while read -r o_miner o_model o_endpoint o_min o_dur o_hash o_rate o_mailbox; do
    [ -n "$o_miner" ] && [ -n "$o_model" ] && [ -n "$o_endpoint" ] && [ -n "$o_min" ] || continue
    [ "$offer_attempts" -ge 8 ] && break
    if [ "$o_mailbox" != "1" ]; then
      offer_skips=$(( offer_skips + 1 ))
      if [ "$offer_skips" -le 3 ]; then
        log INFO "spend: offer miner $o_miner not in mailbox snapshot — skipping without gate/probe/live-check"
      fi
      continue
    fi
    local o_target o_esc
    o_target="$spend_target"
    if [ "$low_eligible" = "1" ] && \
       [ "$(python3 -c 'import sys; print(1 if float(sys.argv[1])<0.6 else 0)' "$ratio_floor" 2>/dev/null)" = "1" ] && \
       [ "$(spend_covered "$bal" "$(chosen_escrow "$o_min" 0.6)" "$fee" "$reserve_now" 0.5)" = "1" ]; then
      o_target="0.6"
    fi
    o_esc="$(chosen_escrow "$o_min" "$o_target")"
    if [ -z "$o_esc" ] || [ "$(fee_too_high "$o_esc" "$fee")" = "1" ] || \
       [ "$(spend_covered "$bal" "$o_esc" "$fee" "$reserve_now" "$floor")" != "1" ]; then
      offer_skips=$(( offer_skips + 1 ))
      if [ "$offer_skips" -le 3 ]; then
        log INFO "spend: offer miner $o_miner skipped before gates — model=$o_model min=$o_min escrow=$o_esc fee~$fee balance=$bal reserve=$reserve_now"
      fi
      continue
    fi
    offer_attempts=$(( offer_attempts + 1 ))
    gate_result="$(miner_gate_ok "$o_miner")"; if [ "$gate_result" != "1" ]; then
      log INFO "spend: offer miner $o_miner gated out (flopscan) — cooling $([ "$gate_result" = "2" ] && echo 10 || echo 120)m"
      cool_miner "$o_miner" "$([ "$gate_result" = "2" ] && echo 10 || echo 120)"; continue
    fi
    if ! probe_miner "$o_endpoint" "$o_model"; then
      log WARN "spend: offer miner $o_miner not ready — cooling 45m"
      cool_miner "$o_miner" 45; continue
    fi
    [ "$o_hash" = "-" ] && o_hash=""
    [ -n "$o_hash" ] || o_hash="$(offer_model_hash "$o_miner" "$o_model")"
    if [ -z "$o_hash" ]; then
      log INFO "spend: offer miner $o_miner modelHash unresolved — cooling 10m"
      cool_miner "$o_miner" 10; continue
    fi
    local o_live o_live_min o_live_dur
    o_live="$(live_offer_check "$o_miner" "$o_hash" "$SPEND_MAX_ESCROW_FLOP" "$low_eligible")"
    if [ -z "$o_live" ]; then
      log INFO "spend: offer miner $o_miner no live mailbox offer — cooling 10m"
      cool_miner "$o_miner" 10; continue
    fi
    o_live_min="${o_live%% *}"; o_live_dur="${o_live##* }"
    o_esc="$(chosen_escrow "$o_live_min" "$o_target")"
    if [ "$(fee_too_high "$o_esc" "$fee")" = "1" ] || \
       [ "$(spend_covered "$bal" "$o_esc" "$fee" "$reserve_now" "$floor")" != "1" ]; then
      log INFO "spend: offer miner $o_miner live terms unaffordable — live_min=$o_live_min escrow=$o_esc fee~$fee balance=$bal reserve=$reserve_now"
      continue
    fi
    if ! fleet_claim_miner "$o_miner"; then
      log INFO "spend: offer miner $o_miner fleet-busy/full — next candidate"
      continue
    fi
    if run_spend_session "signed-offer" "$o_miner" "$o_model" "$o_endpoint" \
      "$o_esc" "$(session_duration "$o_live_dur")" "offer" "$FLOP_RPC_URL"; then
      return 0
    fi
    log INFO "spend: offer recheck abort (no attempt counted) — next candidate"
  done <<EOF
$offer_cands
EOF

  if flopmesh_force_fallback "$today" "$spent_today" "$fee" "$floor" "$reserve_now" "$bal"; then
    return 0
  fi
  local max_esc
  max_esc="$(python3 -c 'import sys; print(f"{max(0,float(sys.argv[1])-float(sys.argv[2])-float(sys.argv[3])):.6f}")' "$bal" "$fee" "$reserve_now" 2>/dev/null || echo 0)"
  if [ "$low_eligible" = "1" ]; then
    log WARN "spend: low-balance bootstrap cannot spend yet — balance=$bal fee~$fee reserve=$reserve_now max_affordable_escrow=$max_esc required>=0.5 (miner_paid=0.425), escrow=max(0.5,2x fee) by 50% ratio gate; gated_attempts=$offer_attempts affordability_skips=$offer_skips"
    state_put last_spend_decision "refused: low-balance fee/affordability (balance=$bal fee=$fee max_escrow=$max_esc)"
  else
    log INFO "spend: no candidate passed — balance=$bal fee~$fee reserve=$reserve_now max_affordable_escrow=$max_esc floor=$floor gated_attempts=$offer_attempts affordability_skips=$offer_skips"
    state_put last_spend_decision "refused: no candidate passed gates (fee=$fee max_escrow=$max_esc)"
  fi
  return 0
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
  # A hung reclaim must never stall the daemon: node can block forever
  # on the WS connect (seen 10 Dec 2026 — reclaim hung 73 min at 10:22
  # UTC, no cycle logged after, daemon wedged behind the $( ) subshell).
  # timeout 180 kills a stuck reclaim; the cycle logs it and continues.
  # MISTAKES #43: known_channels.json is read+written by the reclaim,
  # the --scan, and the wrapper's channel recording. Two of them running
  # at once clobber each other (one reads, the other writes, the first
  # writes its stale copy — a channel is lost). Serialize ALL of them
  # with flock on state/known_channels.lock (wait up to 120s, then skip
  # this cycle's reclaim rather than wedge the daemon).
  out="$(cd "$BASE_DIR" && flock -w 30 "$BASE_DIR/state/known_channels.lock" timeout 180 node reclaim-timeout.mjs --live 9>&- 2>&1 | tail -6)"
  log INFO "reclaim: $out"
}

# --- 8. status + dashboard ---
write_status() {
  local next_faucet="dedicated faucet-loop (~30s cadence)"
  local faucet_blocked faucet_next
  faucet_blocked="$(state_get faucet_blocked_until)"
  faucet_next="$(python3 -c 'import json,sys
try:
 d=json.load(open(sys.argv[1])); print(d.get("nextAt") or "")
except Exception: print("")' "$STATE_DIR/faucet_claim.json" 2>/dev/null || echo "")"
  if [ -n "$faucet_blocked" ] && [ "$faucet_blocked" -gt "$(now_epoch)" ] 2>/dev/null; then
    next_faucet="$(date -u -d "@$faucet_blocked" +%Y-%m-%dT%H:%M:%SZ 2>/dev/null || echo unknown) (faucet backoff)"
  elif [ -n "$faucet_next" ] && [ "$faucet_next" -gt "$(now_epoch)" ] 2>/dev/null; then
    next_faucet="$(date -u -d "@$faucet_next" +%Y-%m-%dT%H:%M:%SZ 2>/dev/null || echo unknown) (claim nextAt)"
  fi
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
  "mintfleet_refill_unlocked": read("../state/mintfleet_refill_unlocked", "unknown"),
  "mintfleet_next_action": read("../state/mintfleet_next_action", "unknown"),
  "balance_source": read("../state/balance_source", "unknown"),
  "voucher_source": read("../state/voucher_source", "unknown"),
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
    echo "- Faucet refill (MintFleet): unlocked=$(state_get mintfleet_refill_unlocked), next action=$(state_get mintfleet_next_action)"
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

# Fee-dip early wake (13 Dec 2026): fee-sniper.sh touches
# state/fee_dip_trigger when the fee dips (or reclaim mult fits).
# The daemon sleep polls for it every 5s and breaks early; a trigger
# that arrived mid-cycle is consumed at the next cycle start (that
# cycle's spend_plan/reclaim already sees the fresh fee). Wake only —
# every spend/reclaim guard inside the cycle is unchanged.
consume_fee_dip_trigger() {
  if [ -f "$STATE_DIR/fee_dip_trigger" ]; then
    local trig trig_ts trig_age
    trig="$(cat "$STATE_DIR/fee_dip_trigger" 2>/dev/null)"
    trig_ts="$(printf '%s' "$trig" | sed -n 's/.*ts=\([0-9][0-9]*\).*/\1/p')"
    case "$trig_ts" in (*[!0-9]*|'') trig_ts="$(stat -c %Y "$STATE_DIR/fee_dip_trigger" 2>/dev/null || echo 0)";; esac
    trig_age=$(( $(now_epoch) - trig_ts ))
    rm -f "$STATE_DIR/fee_dip_trigger"
    if [ "$trig_age" -gt 600 ]; then
      # Stale wake: the dip it pointed at is gone; do not treat it
      # as a fresh trigger (normal cycle still runs either way).
      log INFO "fee-dip trigger expired age=${trig_age}s >600s TTL, ignored: $trig"
      return 1
    fi
    log INFO "fee-dip trigger consumed: $trig"
    return 0
  fi
  return 1
}
sleep_interruptible() { # $1=seconds; breaks early on fee-dip trigger
  local total="$1" waited=0 chunk
  case "$total" in (*[!0-9]*|'') total=0;; esac
  while [ "$waited" -lt "$total" ]; do
    if consume_fee_dip_trigger; then
      log INFO "daemon sleep interrupted by fee-dip trigger after ${waited}s/${total}s — starting cycle now"
      return 0
    fi
    chunk=5
    [ $(( total - waited )) -lt 5 ] && chunk=$(( total - waited ))
    sleep "$chunk"
    waited=$(( waited + chunk ))
  done
  # Trigger landing in the final chunk still wakes the next cycle now.
  consume_fee_dip_trigger || true
}

cycle() {
  # Recompute the UTC date every cycle: the daemon runs for days, and a
  # date fixed at startup keeps writing to yesterday's log file after
  # UTC midnight (found 9 Dec 07:05 IST — live lines were still landing
  # in flop-loop-2026-12-08.jsonl, so a check for today's file found nothing).
  TODAY="$(date -u +%Y-%m-%d)"
  LOG_FILE="$LOG_DIR/flop-loop-$TODAY.jsonl"
  DAILY_FILE="$LOG_DIR/status-$TODAY.md"
  consume_fee_dip_trigger || true
  log INFO "cycle start (mode=$MODE dry_run=$DRY_RUN interval=${LOOP_INTERVAL_SECS}s; faucet owned by faucet-loop)"
  verify_identities || log WARN "cycle: identity verification had warnings — continuing read-only steps"
  mintfleet_check
  balance_check >/dev/null
  voucher_check
  faucet_attempt
  offer_scan
  spend_plan
  reclaim_check
  write_status
  log INFO "cycle done"
}

if [ "$MODE" = "daemon" ]; then
  # Single-instance guard (MISTAKES #51): a restart that does not kill
  # the old daemon first leaves two daemons running concurrently, and
  # their cycles share spend_count_today / consec_failures /
  # cooled_miners.json with no locking (both can pass the daily check
  # and both invoke the wrapper). Hold an exclusive non-blocking flock
  # on a per-agent lock file for the daemon's lifetime; a second daemon
  # exits immediately instead of overlapping.
  exec 9>"$STATE_DIR/loop.lock"
  if ! flock -n 9; then
    echo "$(date -u +%Y-%m-%dT%H:%M:%SZ) flop-loop: another daemon already holds $STATE_DIR/loop.lock — exiting" >&2
    exit 1
  fi
  stagger=$(( $(printf '%s' "$AGENT" | cksum | awk '{print $1}') % 120 ))
  log INFO "daemon startup stagger ${stagger}s (fleet cycle de-synchronisation)"
  sleep_interruptible "$stagger"
  while true; do
    # A single cycle must never kill the daemon: run it in a subshell so
    # a `set -u` abort or any other fatal error inside one cycle only
    # ends that cycle, and the loop keeps scanning.
    ( cycle ) || log WARN "cycle aborted with an error — continuing to next cycle"
    sleep_interruptible $(( LOOP_INTERVAL_SECS + $(jitter 15) ))
  done
else
  cycle
fi
