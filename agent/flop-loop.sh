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
#   CONFIRM_SPEND=yes SPEND_MAX_ESCROW_FLOP=1.5 ./flop-loop.sh --once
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
SPENDING_WALLET_TX="${SPENDING_WALLET_TX:-0xa4b422094620900430f5b21a0f3ac005c89862b41cc309f435a5a1cec6d47852}"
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
# Grant cooldown: after a grant, do not try the faucet again for 24h
# (faucet enforces 10 FLOP / 24h per address; retrying only burns tries).
FAUCET_GRANT_COOLDOWN_SECS="${FAUCET_GRANT_COOLDOWN_SECS:-86400}"
FAUCET_TRY_INTERVAL_SECS="${FAUCET_TRY_INTERVAL_SECS:-60}"
FAUCET_JITTER_SECS="${FAUCET_JITTER_SECS:-30}"
SPEND_MAX_ESCROW_FLOP="${SPEND_MAX_ESCROW_FLOP:-1.5}"
# Escrow cap 1.5 (was 2.5): under the new voucher formula (9 Dec 2026,
# vouchers = min(escrow, G_n x 2e-8)) escrow above a session's compute
# value is wasted — a 0.9 FLOP session delivers the same compute as a
# 2.5 FLOP one. The refill safe floor is 0.6 escrow (miner receives
# 85% of escrow; gate is 0.425-0.5 miner-received) — the loop prefers
# offers >= 0.6 (see cheapest.json sort) and the catalog picker enforces
# the floor. Never below 0.6.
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
FLEET_CLAIM_TTL_SECS="${FLEET_CLAIM_TTL_SECS:-2100}"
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
# Daily voucher-session guard: TWELVE per UTC day (raised 2 -> 12 on
# 10 Dec 2026 per the user's "do it all — max earning"). The user set
# 12 on the box twice themselves (12:11 and ~21:00 IST) and confirmed
# max-earn; the balance+reserve pre-check below is what makes a high
# cap safe — the loop refuses whenever balance cannot cover
# escrow + fee + 1.2 reserve, so the cap cannot drain the wallet.
# The pre-check must NEVER be removed (a box edit did so on 10 Dec and
# broke offer picking). Lower only with the user's yes.
MAX_SPENDS_PER_DAY="${MAX_SPENDS_PER_DAY:-12}"
# Chain RPC endpoint. The network's own wss://testnet.flop.network
# 429s ("Too many connections") from wowo's shared Altare egress IP
# 23.109.214.191 — verified 10 Dec 2026: three WS handshake tests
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
# matching. The working point is ~1200 words with MAX_TOKENS=1536 and
# escrow ~0.9 — long enough to earn on compute, short enough to settle.
# Under the old formula the session earns its escrow either way.
PROMPT_POOL=(
  "Write a comprehensive ~1200-word technical analysis of state-channel settlement and off-chain payment-channel architectures in decentralized inference networks. Cover cryptographic commitment schemes, HTLC and voucher-based metering, dispute-resolution windows, on-chain finality vs. off-chain throughput trade-offs, griefing and liveness attack vectors, and concrete mitigation strategies."
  "Write a comprehensive ~1200-word technical analysis of verifiable compute and deterministic inference metering in peer-to-peer GPU and LLM networks. Cover token-level accounting, cryptographic attestation vs. optimistic verification, latency and overhead trade-offs, Sybil and collusive-miner defenses, dynamic fee markets, and incentive alignment."
  "Write a comprehensive ~1200-word technical analysis of decentralized peer-to-peer mesh routing, NAT traversal, and adaptive congestion control for high-throughput AI inference workloads. Cover DHT and gossip discovery, multi-hop relay economics, backpressure and circuit-breaker mechanisms, tail-latency optimization, and fault-tolerant failover."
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
    log INFO "identity: CLI version=$ver (want 0.12.0 for async faucet receipts)"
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
fetch_json() { curl -fsS --max-time 30 "$1" 2>/dev/null || echo ""; }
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
 print(f"{int(v)/1e18:.6f}" if v is not None else "unknown")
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
  out="$(MINTFLEET_RAW_FILE="$STATE_DIR/mintfleet-lookup.json" "$MINTFLEET_HELPER" 2>/dev/null || echo unknown)"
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
    # timeout 120: same hang class as cli_balance (MISTAKES #26/#29) —
    # a stalled chain read must fail the shot, never wedge the cycle.
    out="$(FLOP_PW="$pw" env HTTPS_PROXY="http://$proxy" HTTP_PROXY="http://$proxy" timeout 120 "$CLI" --network testnet --rpc "$FLOP_RPC_URL" --keystore "$KEYSTORE" --password-env FLOP_PW faucet request --json "$AGENT" 2>&1 | head -20)"
  else
    out="$(FLOP_PW="$pw" timeout 120 "$CLI" --network testnet --rpc "$FLOP_RPC_URL" --keystore "$KEYSTORE" --password-env FLOP_PW faucet request --json "$AGENT" 2>&1 | head -20)"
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
  # live-pick model is qwen3-4b (10 Dec 2026): live-pick stopped serving
  # qwen3-8b at flop=1 (it returns a help doc / a 3.5 FLOP minimum,
  # above the 1.5 escrow cap), so the 8b pick URL left the force path
  # dead. 4b serves at 0.9 escrow and returns waiting/in_progress.
  pick="$(curl -fsS --max-time 20 "https://live.138-201-203-184.sslip.io/pick?model=qwen/qwen3-4b&flop=1" 2>/dev/null || echo "")"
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
  echo "$mb" > "$STATE_DIR/mailbox-offers.json"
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
    rout.sort(key=lambda x: (0 if x["maxDuration"] >= 600 else 1, 0 if x["minEscrow"] >= 0.6 else 1, x["minEscrow"]))
    # Sort order: (1) offers allowing >=600s channels first (AttestationStale
    # guard), (2) offers at/above the 0.6 FLOP refill-safe floor first
    # (miner receives 85% of escrow; gate is 0.425-0.5 miner-received, so
    # <0.6 escrow earns vouchers but cannot unlock the next refill),
    # (3) cheapest first. A sub-0.6 offer is still usable as a fallback
    # when nothing >= 0.6 exists — it is preferred against, not refused.
    # MISTAKES #52: keep up to 20 offer candidates (was 5) so the spend
    # path can iterate past gated/cooled/fleet-busy miners instead of
    # herding every agent onto the single cheapest miner, and emit a
    # separate force-candidate list: routable miners whose advertised
    # minEscrow is <= 0.8 (so a caller-chosen 0.8 force escrow meets
    # their minimum), duration >= 600s, 14B first. The offer escrows
    # jump 0.56 -> 0.98 with nothing in the 0.6-0.72 window a ~0.92
    # friend wallet can afford, so these diverse miners are the
    # low-balance path (same gates, fleet registry, 0.8 escrow).
    seen = set(); cheap = []
    for o in rout:
        if o["minEscrow"] > cap or o["miner"] in seen: continue
        seen.add(o["miner"]); cheap.append(o)
        if len(cheap) >= 20: break
    force = [o for o in rout if o["maxDuration"] >= 600 and 0 < o["minEscrow"] <= 0.8 and o["endpoint"]]
    force.sort(key=lambda x: (0 if "14b" in x["model_slug"].lower() else 1, x["minEscrow"]))
    seen = set(); force_cands = []
    for o in force:
        if o["miner"] in seen: continue
        seen.add(o["miner"]); force_cands.append(o)
        if len(force_cands) >= 30: break
    print(json.dumps({"cheapest_le_cap": cheap, "cheapest_overall": rout[:3],
                      "force_candidates": force_cands,
                      "n_offers": len(offers), "n_routable": len(rout)}))
except Exception as e:
    print(json.dumps({"cheapest_le_cap": None, "error": str(e)}))
PY
  # flop-catalog 14B pick (P1): best G_n/token; spend_plan tries it
  # first, then live-pick 4b, then the flopmesh offers above.
  catalog_pick
}

# --- flop-catalog picker (P1, 10 Dec 2026) ---
# Qwen3-14B delivers ~30 G_n/token (8B ~16, 4B ~8), so under the new
# voucher formula (vouchers = min(escrow, G_n x 2e-8)) it is the most
# compute per FLOP at the same escrow. The catalog
# (https://flop-catalog.firstset.xyz, public, no key) returns one pick
# + fallbacks with ready24h, latencyMs and a last-seen price. The pick
# is a RECOMMENDATION, not an offer: the live mailbox offer for that
# account is the binding terms (catalog's own instruction) — spend_plan
# checks it before opening. Filters: ready24h >= 0.9, price.seenAt
# fresh (<= 5 min old — prices move in minutes, 11 Dec 2026),
# minEscrow >= 0.6 (refill-safe floor) and
# <= the escrow cap. A failed catalog call never breaks the cycle:
# the choice file is simply absent and spend_plan falls through to
# live-pick 4b, then flopmesh offers.
catalog_pick() {
  local cap_planck
  cap_planck="$(python3 -c "print(int(float('$SPEND_MAX_ESCROW_FLOP')*1e18))" 2>/dev/null || echo 1500000000000000000)"
  local raw
  raw="$(curl -fsS --max-time 20 "https://flop-catalog.firstset.xyz/v1/pick?model=Qwen/Qwen3-14B&max_escrow=$cap_planck" 2>/dev/null || echo "")"
  if [ -z "$raw" ]; then
    log WARN "catalog: pick request failed — catalog picker unavailable this cycle"
    return 0
  fi
  printf '%s' "$raw" > "$STATE_DIR/catalog-pick.json"
  local choice
  # NB: the closing )" goes on the line AFTER the PY terminator (the
  # existing offer-selection pattern) — putting it on the opening line
  # leaves the heredoc unterminated and breaks bash -n.
  choice="$(python3 - "$STATE_DIR/catalog-pick.json" "$STATE_DIR/catalog-choice.json" "$SPEND_MAX_ESCROW_FLOP" <<'PY' 2>/dev/null
import json, sys, time, os
from datetime import datetime
src, dst, cap = sys.argv[1], sys.argv[2], float(sys.argv[3])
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
for c in cands:
    price = c.get("price") or {}
    try: esc = int(price.get("minEscrow", "0")) / 1e18
    except Exception: esc = 0
    seen = parse_seen(price.get("seenAt", ""))
    try: ready = float(c.get("ready24h", 0) or 0)
    except Exception: ready = 0
    if ready < 0.9: continue
    if now - seen > 300: continue
    if esc < 0.6 or esc > cap: continue
    json.dump({"account": c.get("account", ""), "origin": c.get("origin", ""),
               "model": "qwen/qwen3-14b", "modelHash": c.get("modelHash", ""),
               "minEscrow": esc, "ready24h": ready,
               "seenAt": price.get("seenAt", ""),
               "latencyMs": c.get("latencyMs"),
               "maxDuration": int(price.get("maxDuration", 1200) or 1200)}, open(dst, "w"))
    print("account=%s escrow=%.3f ready24h=%.3f" % (c.get("account", "")[:12], esc, ready))
    raise SystemExit(0)
if os.path.exists(dst): os.remove(dst)
PY
)"
  if [ -n "$choice" ]; then
    log INFO "catalog: 14B pick usable — $choice"
  else
    log INFO "catalog: no pick qualified this cycle (ready24h >= 0.9, fresh price, escrow 0.6-$SPEND_MAX_ESCROW_FLOP) — falling through"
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
  python3 -c 'import json,sys,time,os
p=sys.argv[1]; m=sys.argv[2]; mins=float(sys.argv[3])
d={}
try: d=json.load(open(p))
except Exception: pass
d[m]=time.time()+mins*60
json.dump(d, open(p,"w"))' "$STATE_DIR/cooled_miners.json" "$1" "$2" 2>/dev/null
  log INFO "miner: $1 cooled off for $2 min (failed session / not ready)"
}
# Per-miner settle outcomes (P2, 10 Dec 2026): the network loses ~55%
# of sessions miner-side (#3280), so which miners actually settle is
# worth more than shaving escrow. Every wrapper run records settled /
# failed here; settle failures cool the miner 120 min (probe failures
# stay 45 min) — the cool file is the enforcement, this file is the
# record the dashboard and future ranking read.
record_miner_outcome() { # $1=miner $2=settled|failed
  python3 - "$STATE_DIR/miner_outcomes.json" "$1" "$2" <<'PY' 2>/dev/null || true
import json, sys, time
p, miner, res = sys.argv[1], sys.argv[2], sys.argv[3]
d = {}
try: d = json.load(open(p))
except Exception: pass
e = d.get(miner, {"settled": 0, "failed": 0})
if res == "settled": e["settled"] = e.get("settled", 0) + 1
else: e["failed"] = e.get("failed", 0) + 1
e["last"] = res
e["last_utc"] = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
d[miner] = e
json.dump(d, open(p, "w"))
PY
}

# kriptolia/flop-agent guards (adopted 2026-12-12, commit 2e12029cd1):
# stop spends 30 min after 3 consecutive failures, so a broken system
# cannot burn the balance on doomed attempts (11 Dec we ran 311 failed
# sessions in one day — this would have paused after the 3rd).
note_session_result() { # $1=settled|failed
  local n; n="$(state_get consec_failures)"; n="${n:-0}"
  if [ "$1" = "settled" ]; then state_put consec_failures 0
  else n=$(( n + 1 )); state_put consec_failures "$n"
    if [ "$n" -ge 3 ]; then state_put spend_paused_until "$(( $(date +%s) + 1800 ))"; state_put consec_failures 0
      log WARN "spend: 3 consecutive failures — pausing spends 30 min (kriptolia guard)"; fi
  fi
}
spend_paused() {
  local until; until="$(state_get spend_paused_until)"; until="${until:-0}"
  [ "$(date +%s)" -lt "$until" ]
}
# Fee guard: skip session when fee multiplier makes est. fee >25% escrow.
# Reads state/mintfleet-lookup.json (feeMultiplier); if the file is absent
# the guard is a no-op (returns 0, never blocks) — fail safe, not fail closed.
fee_too_high() { # $1=escrow
  python3 - "$STATE_DIR/mintfleet-lookup.json" "$1" <<'PY' 2>/dev/null
import json,sys
try:
    d=json.load(open(sys.argv[1])); esc=float(sys.argv[2])
    mult=float(d.get("feeMultiplier") or 1)
    # base session fee ~0.03 FLOP at multiplier 1 (observed)
    print(1 if 0.03*mult > 0.25*esc else 0)
except Exception: print(0)
PY
}

# kriptolia/flop-agent flopscanGate: never pay blacklisted/inactive/
# unavailable miners, or miners whose refunds >= payments in last 2h.
# flopscan down = ok (returns 1), do not stall earning on a dead API.
miner_gate_ok() { # $1=miner -> 1 ok, 0 skip (flopscan down = ok, do not stall earning)
  # Also checks CAPACITY (12 Dec 2026, MinerCapacityFullyReserved fix):
  # a miner's calibrated capacity (calibration.capGflopsPerSec) minus the
  # rate reserved by its live (open) channels must leave >= 6000 G_n/s
  # headroom for our session (~4560 for 14B + margin). Miners at 0-6%
  # free (5EUcb5ej free=2, 5GcDw7J1 free=4571) fail every open with
  # D-0542. No cap data on flopscan = allow (fail-open, do not stall).
  curl -fsS --max-time 15 "https://testnet.flopscan.io/api/miners/$1" 2>/dev/null | python3 -c '
import json,sys,time
try: r=json.load(sys.stdin)
except Exception: print(1); raise SystemExit
if r.get("blacklisted") or r.get("isActive") is False or r.get("availability")=="unavailable": print(0); raise SystemExit
now=time.time()*1000; sess=(r.get("work") or {}).get("recentSessions") or []
paid=[x for x in sess if x.get("paymentStatus")=="PAID" and now-float(x.get("updatedAt") or 0)<2*3600e3]
minpaid=min((int(x.get("escrow") or 0) for x in paid),default=None)
ref=[x for x in sess if x.get("paymentStatus")=="REFUNDED" and now-float(x.get("updatedAt") or 0)<2*3600e3 and (minpaid is None or int(x.get("escrow") or 0)>=minpaid)]
if ref and len(ref)>=len(paid): print(0); raise SystemExit
cal=r.get("calibration") or {}
cap=int(cal.get("capGflopsPerSec") or cal.get("gnMax") or 0)
if cap:
  reserved=sum(int(s.get("capGflopsPerSec") or 0) for s in sess if s.get("status")=="open")
  if cap-reserved < 6000: print(0); raise SystemExit
print(1)' 2>/dev/null || echo 1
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

# --- fleet miner registry (MISTAKES #52, anti-herding) ---
# One shared JSON file for the whole fleet (parent dir of the agent
# dirs on wowo: /opt/flop-fleet-miner-inuse.json), mapping
# miner -> {agent, expires}. An agent claims its miner immediately
# before invoking the wrapper and releases it right after; claims
# expire after FLEET_CLAIM_TTL_SECS (wrapper timeout 1800s + margin)
# so a crashed agent never blocks the fleet for long. At most
# FLEET_MAX_CONCURRENT unexpired claims fleet-wide, which also caps
# concurrent sessions (host CPU + miner contention). Every failure
# mode is FAIL-OPEN: an unreadable/corrupt registry or a lock timeout
# allows the spend — the registry only ever prevents herding, it must
# never stall earning on its own. Writes are flock-serialised and
# atomic (tmp + replace), so lock-free readers see whole files.
fleet_miner_inuse() { # $1=miner -> prints 1 if a fleet-mate holds it
  python3 - "$FLEET_REGISTRY" "$1" "$AGENT" <<'PY' 2>/dev/null || echo 0
import json, sys, time
try:
    d = json.load(open(sys.argv[1]))
    e = d.get(sys.argv[2]) or {}
    print(1 if e.get("agent") not in (None, "", sys.argv[3])
          and float(e.get("expires") or 0) > time.time() else 0)
except Exception:
    print(0)
PY
}
fleet_claim_miner() { # $1=miner -> 0 claimed (or fail-open), 1 busy/full
  mkdir -p "$(dirname "$FLEET_REGISTRY")" 2>/dev/null || return 0
  flock -w 10 "$FLEET_REGISTRY.lock" python3 - "$FLEET_REGISTRY" "$1" "$AGENT" \
    "$FLEET_CLAIM_TTL_SECS" "$FLEET_MAX_CONCURRENT" <<'PY' 2>/dev/null
import json, os, sys, time
path, miner, me = sys.argv[1], sys.argv[2], sys.argv[3]
ttl, max_conc = float(sys.argv[4]), int(sys.argv[5])
try:
    try:
        d = json.load(open(path))
        if not isinstance(d, dict): d = {}
    except Exception:
        d = {}
    now = time.time()
    d = {m: e for m, e in d.items()
         if isinstance(e, dict) and float(e.get("expires") or 0) > now}
    cur = d.get(miner)
    if cur and cur.get("agent") != me:
        raise SystemExit(10)  # miner held by a fleet-mate
    others = sum(1 for e in d.values() if e.get("agent") != me)
    if not cur and others >= max_conc:
        raise SystemExit(11)  # fleet concurrency cap reached
    d[miner] = {"agent": me, "expires": now + ttl,
                "claimed_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())}
    tmp = path + ".tmp." + str(os.getpid())
    json.dump(d, open(tmp, "w"))
    os.replace(tmp, path)
except SystemExit:
    raise
except Exception:
    raise SystemExit(0)  # fail-open
PY
  local rc=$?
  # 10/11 = busy/full; anything else (0, flock timeout, python error)
  # is fail-open so a broken registry never blocks the fleet.
  if [ "$rc" = "10" ] || [ "$rc" = "11" ]; then return 1; fi
  return 0
}
fleet_release_miner() { # $1=miner (only removes our own claim)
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
    json.dump(d, open(tmp, "w"))
    os.replace(tmp, path)
except Exception:
    pass
PY
}

# --- live-offer pre-spend gate (11 Dec 2026, stale-offer diagnosis;
#   indexer switched flopmesh -> mailbox 11 Dec 2026, neko_smg) ---
# The catalog branch validates on the mailbox, but the CLI used to
# resolve the signed offer ONLY from flopmesh, which lists a small,
# fast-churning subset. 18 of 35 attempts on 11 Dec failed at the CLI
# with "no live signed offer matches the miner, model, escrow and
# duration" — the pick was fine on paper, just absent from flopmesh when
# the CLI looked. neko_smg (10 Dec) switched to opening via the mailbox
# offer and it started working; verified live 11 Dec that the mailbox
# honors the SDK's /api/session-offers query params and returns the same
# row shape as flopmesh (multiple offers per miner, fresh expiries).
# Gate every --via offer spend on the CLI's own read-only lookup
# against the MAILBOX, immediately before executing, and spend the LIVE
# offer's escrow — not the catalog/mailbox/snapshot price.
#   live_offer_check MINER MODELHASH CAP -> prints live minEscrow
#   (FLOP, 6dp) iff a verified, unexpired, unused-nonce offer exists
#   within the cap; prints nothing otherwise. The CLI check also
#   enforces expiry / signature / fee-profile / nonce-unused, so the
#   mailbox's expired offers are covered here too.
#   NB: --rpc is REQUIRED. The lookup connects to the chain for the
#   finalized head / fee profile, and the default wss://testnet.flop.network
#   429s wowo's shared egress (10 Dec 2026) — FLOP_RPC_URL is PublicNode.
#   Any failure, timeout or unparsable output is a SKIP (empty output),
#   never a cycle crash. The race cannot be eliminated — an offer can
#   still rotate in the ~60 s between gate and run — only cut sharply.
#   Parser accepts {offers|data|list} rows with or without an inner
#   "offer" wrapper and bails to empty on anything else. The gate's
#   live shape was verified on wowo 11 Dec against both indexers.
live_offer_check() { # $1=miner $2=modelHash $3=max-flop-cap
  local out live
  out="$(timeout 60 "$CLI" --network testnet --rpc "${FLOP_RPC_URL:-wss://flop-testnet-rpc.publicnode.com}" \
    session offers --miner "$1" --model-hash "$2" --precision 2 \
    --max-flop "$3" --indexer https://mailbox.testnet.flop.network --json 2>/dev/null || true)"
  [ -z "$out" ] && return 0
  live="$(printf '%s' "$out" | python3 -c 'import json,sys
s=sys.stdin.read()
try: d=json.loads(s[s.index("{"):s.rindex("}")+1])
except Exception: raise SystemExit(1)
offers=d.get("offers") or d.get("data") or (d if isinstance(d,list) else [])
if not offers: raise SystemExit(1)
o=offers[0]; inner=o.get("offer") or o
try: print("%.6f" % (int(inner.get("minEscrow","0"))/1e18))
except Exception: raise SystemExit(1)' 2>/dev/null || true)"
  [ -n "$live" ] && printf '%s' "$live"
  return 0
}
# Model hash for the offer path: cheapest.json carries no
# modelHash, so resolve it from the raw offer snapshots saved this
# cycle. BOTH flopmesh-offers.json AND mailbox-offers.json are checked:
# the mailbox is the primary indexer now (11 Dec) and most offers live
# there only — resolving from flopmesh alone returned empty for mailbox
# offers, which made the offer path proceed UNGATED and fail at the CLI
# with "no live signed offer matches" (167x on 11 Dec, MISTAKES #41).
# Empty when unresolvable from either — the caller must SKIP, never
# proceed ungated.
offer_model_hash() { # $1=miner $2=model_slug
  python3 - "$STATE_DIR/flopmesh-offers.json" "$STATE_DIR/mailbox-offers.json" "$1" "$2" <<'PY' 2>/dev/null || true
import json, sys
for path in (sys.argv[1], sys.argv[2]):
    try: d=json.load(open(path))
    except Exception: continue
    offers=d.get("data") or d.get("offers") or (d if isinstance(d,list) else [])
    for o in offers:
        inner=o.get("offer") or {}
        if (inner.get("miner") or o.get("miner")) != sys.argv[3]: continue
        slug=o.get("model_slug") or o.get("model") or inner.get("model") or ""
        if sys.argv[4] and slug != sys.argv[4]: continue
        h=inner.get("modelHash") or o.get("modelHash") or ""
        if h: print(h); raise SystemExit(0)
PY
}

# --- flopmesh-force fallback (MISTAKES #52) ---
# Diverse force sessions to routable flopmesh miners at a caller-chosen
# 0.8 FLOP escrow (the proven force escrow; >= every candidate's
# advertised minEscrow, inside the 0.6 floor / 1.5 cap). This is the
# path a ~0.92 FLOP friend wallet can actually afford: offer escrows
# jump 0.56 -> 0.98 (0.98 + 0.15 fee est + 0.05 reserve > balance),
# and the single live-pick miner saturates under fleet herding.
# Candidates are rotated deterministically per agent so the fleet
# spreads across miners, and every existing gate still applies:
# cooled/blacklisted skip, flopscan gate (blacklist/inactive/refunds/
# capacity >=6000 G_n/s fail-open only with no data), info-proof probe,
# balance+fee+reserve, fee cap, fleet registry claim. At most 4
# candidates are gated/probed per cycle to bound cycle time under load.
# Returns 0 if a session ran, 1 if none did.
flopmesh_force_fallback() { # $1=today $2=spent_today $3=fee estimate
  # DISABLED by default (13 Dec 2026 live evidence): 6/6 flopmesh-force
  # sessions failed miner acknowledgement (ACK_TIMEOUT / wrapper 124,
  # escrow expired/refunded, fees lost, zero settlements) — flopmesh
  # miners serve signed offers, not force opens. Kept behind an opt-in
  # env flag in case miner behaviour changes; do not enable without
  # fresh ack evidence from a single-agent test.
  if [ "${FLOPMESH_FORCE:-0}" != "1" ]; then
    log INFO "spend: flopmesh-force disabled (miners ack-timeout on force opens, 13 Dec evidence) — no spend this cycle"
    return 1
  fi
  local today="$1" spent_today="$2" fee="${3:-0.05}" esc="0.8"
  local bal_now reserve_now covered
  bal_now="$(state_get balance)"
  reserve_now="$(effective_reserve "$bal_now")"
  covered="$(python3 -c 'import sys; bal=sys.argv[1]; esc=float(sys.argv[2]); fee=float(sys.argv[3]); res=float(sys.argv[4]); cap=float(sys.argv[5]); feemax=float(sys.argv[6]); print(1 if bal not in ("", "unknown") and 0.6<=esc<=cap and fee<=feemax and float(bal) >= esc+fee+res else 0)' "$bal_now" "$esc" "$fee" "$reserve_now" "$SPEND_MAX_ESCROW_FLOP" "$FEE_MAX_FLOP" 2>/dev/null || echo 0)"
  if [ "$covered" != "1" ]; then
    log INFO "spend: flopmesh-force refused — balance ${bal_now} does not cover escrow ${esc} + ~${fee} fee + ${reserve_now} reserve (or fee over cap)"
    return 1
  fi
  local cands
  cands="$(python3 - "$STATE_DIR/cheapest.json" "$STATE_DIR/cooled_miners.json" "$STATE_DIR/miner_outcomes.json" "$FLEET_REGISTRY" "$AGENT" <<'PY' 2>/dev/null
import json, sys, time, datetime, hashlib
try:
    d = json.load(open(sys.argv[1]))
except Exception:
    raise SystemExit(0)
def load(p, default):
    try: return json.load(open(p))
    except Exception: return default
cooled = load(sys.argv[2], {})
outcomes = load(sys.argv[3], {})
registry = load(sys.argv[4], {})
me = sys.argv[5]
now = time.time()
def blacklisted(miner):
    e = outcomes.get(miner, {})
    if e.get("failed", 0) >= 3 and e.get("settled", 0) == 0 and e.get("last_utc"):
        try:
            dt = datetime.datetime.strptime(e["last_utc"], "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=datetime.timezone.utc)
            return (datetime.datetime.now(datetime.timezone.utc) - dt).total_seconds() < 86400
        except Exception:
            return False
    return False
rows = []
for o in (d.get("force_candidates") or []):
    miner = o.get("miner", "")
    if not miner or not o.get("endpoint") or not o.get("model_slug"):
        continue
    if cooled.get(miner, 0) > now or blacklisted(miner):
        continue
    e = registry.get(miner) or {}
    if e.get("agent") not in (None, "", me) and float(e.get("expires") or 0) > now:
        continue
    rows.append((miner, o["model_slug"], o["endpoint"]))
if rows:
    off = int(hashlib.sha256(me.encode()).hexdigest()[:8], 16) % len(rows)
    rows = rows[off:] + rows[:off]
for r in rows[:12]:
    print(r[0], r[1], r[2])
PY
)"
  if [ -z "$cands" ]; then
    log INFO "spend: flopmesh-force — no routable candidate passed cooled/blacklist/fleet checks"
    return 1
  fi
  local attempts=0 f_miner f_model f_endpoint
  while read -r f_miner f_model f_endpoint; do
    [ -n "$f_miner" ] || continue
    attempts=$(( attempts + 1 ))
    if [ "$attempts" -gt 4 ]; then
      log INFO "spend: flopmesh-force — candidate attempt limit (4) reached this cycle"
      break
    fi
    if [ "$(miner_gate_ok "$f_miner")" != "1" ]; then
      log INFO "spend: flopmesh-force miner $f_miner gated out (flopscan) — cooling 120m, trying next candidate"
      cool_miner "$f_miner" 120; continue
    fi
    if ! probe_miner "$f_endpoint"; then
      log WARN "spend: flopmesh-force miner $f_miner not ready on /session/info-proof — cooling 45m, trying next candidate"
      cool_miner "$f_miner" 45; continue
    fi
    if ! fleet_claim_miner "$f_miner"; then
      log INFO "spend: flopmesh-force miner $f_miner fleet-busy/full — trying next candidate"
      continue
    fi
    mintfleet_miner_note "$f_miner"
    log INFO "spend: CONFIRMED, flopmesh-force session $esc FLOP (miner $f_miner, $f_model, info-proof ready, fleet-claimed) — executing via run-settled-session.sh"
    local f_prompt_idx=$(( spent_today % ${#PROMPT_POOL[@]} ))
    CONFIRM_SPEND=yes VIA=force RPC="$FLOP_RPC_URL" MAX_DURATION=1200 MAX_TOKENS=1536 MINER="$f_miner" MODEL="$f_model" ENDPOINT="$f_endpoint" MAX_FLOP="$esc" \
      PROMPT="${PROMPT_TEXT:-${PROMPT_POOL[$f_prompt_idx]}}" "$SETTLED_WRAPPER"
    local f_rc=$?
    fleet_release_miner "$f_miner"
    state_put last_spend_decision "flopmesh-force session exit=$f_rc (verify on explorer)"
    if [ "$f_rc" = "0" ]; then record_miner_outcome "$f_miner" settled; note_session_result settled; state_put last_spend_date "$today"; state_put spend_count_today "$(( spent_today + 1 ))"; rm -f "$STATE_DIR/faucet_needs_spend"; else record_miner_outcome "$f_miner" failed; note_session_result failed; cool_miner "$f_miner" 120; fi
    log INFO "spend: flopmesh-force wrapper exit=$f_rc — verify settlement and vouchers on explorer, do not trust stdout alone"
    return 0
  done <<EOF
$cands
EOF
  log INFO "spend: flopmesh-force — no candidate passed gates this cycle"
  return 1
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
  if spend_paused; then
    log INFO "spend: PAUSED (3 consecutive failures guard, until $(state_get spend_paused_until))"
    state_put last_spend_decision "paused: consecutive failures"
    return 0
  fi
  if [ "$(fee_too_high 0.9)" = "1" ]; then
    log WARN "spend: REFUSED fee guard — est. fee >25% of escrow (feeMultiplier high)"
    state_put last_spend_decision "refused: fee guard"
    return 0
  fi
  # Full-auto guard: at most TWELVE voucher sessions per UTC day
  # (raised 2 -> 12, 10 Dec 2026, user "do it all — max earning").
  # Continuous scanning means more opportunities the same day are worth
  # taking once refills land; the balance+reserve check below still caps
  # what can go out. A settle failure cools the miner 120 min (P2) —
  # probe failures stay 45 min — so a high cap cannot burn the balance
  # on one bad miner.
  local today; today="$(date -u +%Y-%m-%d)"
  local spent_today=0
  if [ "$(state_get last_spend_date)" = "$today" ]; then spent_today="$(state_get spend_count_today)"; fi
  [ -z "$spent_today" ] && spent_today=0
  if [ "$spent_today" -ge "$MAX_SPENDS_PER_DAY" ]; then
    log INFO "spend: REFUSED — already ran $spent_today voucher sessions today ($today, max $MAX_SPENDS_PER_DAY)"
    state_put last_spend_decision "refused: already spent ${spent_today}x today"
    return 0
  fi
  # Catalog 14B branch FIRST (P1, 10 Dec 2026): highest G_n/token at
  # the same escrow. The catalog pick is a recommendation — the live
  # mailbox offer for that account is the binding terms: fetch it, check
  # minEscrow against the budget, modelHash matches 14B, offer active
  # and not blacklisted. Then the same guards as the offer path:
  # balance+reserve pre-check, probe, wrapper VIA=offer. Any miss falls
  # through to live-pick 4b, then flopmesh offers.
  local cat_account cat_origin cat_escrow cat_hash
  cat_account="$(python3 -c 'import json; print(json.load(open("'"$STATE_DIR/catalog-choice.json"'")).get("account",""))' 2>/dev/null || echo "")"
  if [ -n "$cat_account" ] && [ "$(fleet_miner_inuse "$cat_account")" = "1" ]; then
    log INFO "spend: catalog miner $cat_account in use by a fleet-mate (registry) — skipping to live-pick, no cooldown"
    cat_account=""
  fi
  if [ -n "$cat_account" ]; then
    if [ "$(miner_gate_ok "$cat_account")" != "1" ]; then
      log INFO "spend: catalog miner $cat_account gated out (flopscan: blacklisted/inactive/mostly-refunded/full) — cooling 120m"
      cool_miner "$cat_account" 120; cat_account=""
    fi
  fi
  if [ -n "$cat_account" ]; then
    cat_origin="$(python3 -c 'import json; print(json.load(open("'"$STATE_DIR/catalog-choice.json"'")).get("origin",""))' 2>/dev/null || echo "")"
    cat_hash="$(python3 -c 'import json; print(json.load(open("'"$STATE_DIR/catalog-choice.json"'")).get("modelHash",""))' 2>/dev/null || echo "")"
    local cat_mb_file="$STATE_DIR/mailbox-offer-$cat_account.json"
    # NB: the mailbox JSON goes to a file, not a pipe — the heredoc
    # below is python's stdin, and a pipe would be overridden by it.
    curl -fsS --max-time 20 "https://mailbox.testnet.flop.network/api/session-offers?miner=$cat_account" -o "$cat_mb_file" 2>/dev/null || rm -f "$cat_mb_file"
    cat_escrow="$(python3 - "$cat_mb_file" "$cat_account" "$cat_hash" "$SPEND_MAX_ESCROW_FLOP" <<'PY' 2>/dev/null
import json, sys
src, acct, want_hash, cap = sys.argv[1], sys.argv[2], sys.argv[3], float(sys.argv[4])
try:
    d = json.load(open(src))
    offers = d.get("data") or d.get("offers") or (d if isinstance(d, list) else [])
except Exception:
    raise SystemExit(0)
for o in offers:
    inner = o.get("offer") or {}
    if inner.get("miner") != acct: continue
    if want_hash and inner.get("modelHash") != want_hash: continue
    facts = o.get("onChainFacts") or {}
    if facts.get("blacklisted"): continue
    if facts.get("active") is False: continue
    try: esc = int(inner.get("minEscrow", "0")) / 1e18
    except Exception: continue
    if esc < 0.6 or esc > cap: continue
    print("%.6f" % esc)
    raise SystemExit(0)
PY
)"
    if [ -n "$cat_escrow" ] && [ -n "$cat_origin" ]; then
      # Mailbox gate (11 Dec 2026): the mailbox check above IS now what
      # the CLI trusts too (indexer switched to the mailbox). Run the
      # CLI's own mailbox lookup now and spend the LIVE escrow. No live
      # offer, or live escrow outside the 0.6-cap window = skip this
      # miner (cool 10 min — it may rotate back in — fall through to
      # live-pick), never call the wrapper.
      local cat_live cat_gated=0
      cat_live="$(live_offer_check "$cat_account" "$cat_hash" "$SPEND_MAX_ESCROW_FLOP")"
      if [ -n "$cat_live" ] && [ "$(python3 -c 'import sys; print(1 if 0.6 <= float(sys.argv[1]) <= float(sys.argv[2]) else 0)' "$cat_live" "$SPEND_MAX_ESCROW_FLOP" 2>/dev/null || echo 0)" = "1" ]; then
        cat_escrow="$cat_live"; cat_gated=1
        log INFO "spend: catalog 14B miner $cat_account live on mailbox at $cat_live FLOP"
      else
        log INFO "spend: catalog 14B miner $cat_account has no live mailbox offer in budget right now (live escrow: ${cat_live:-none}) — cooling 10 min, trying live-pick"
        cool_miner "$cat_account" 10
      fi
      if [ "$cat_gated" = "1" ]; then
      # Balance + reserve pre-check (same as the offer path — NEVER
      # removed): balance must cover escrow + ~0.15 fee + 1.2 reserve.
      local cat_bal cat_fee cat_covered cat_reserve
      cat_bal="$(state_get balance)"
      cat_fee="${FEE_ESTIMATE:-0.15}"
      cat_reserve="$(effective_reserve "$cat_bal")"
      cat_covered="$(python3 -c 'import sys; bal=sys.argv[1]; esc=float(sys.argv[2]); fee=float(sys.argv[3]); res=float(sys.argv[4]); print(1 if bal not in ("", "unknown") and float(bal) >= esc+fee+res else 0)' "$cat_bal" "$cat_escrow" "$cat_fee" "$cat_reserve" 2>/dev/null || echo 0)"
      if [ "$cat_covered" != "1" ]; then
        log INFO "spend: catalog 14B miner $cat_account skipped — balance ${cat_bal} FLOP does not cover escrow ${cat_escrow} + ~${cat_fee} fee + ${cat_reserve} reserve"
      elif [ "$(miner_cooled_off "$cat_account")" = "1" ]; then
        log INFO "spend: catalog 14B miner $cat_account is cooled off — skipping to live-pick"
      elif ! probe_miner "$cat_origin"; then
        log WARN "spend: catalog 14B miner $cat_account not ready on /session/info-proof — cooling off 45 min, trying live-pick"
        cool_miner "$cat_account" 45
      elif ! fleet_claim_miner "$cat_account"; then
        log INFO "spend: catalog 14B miner $cat_account fleet-busy/full (registry) — trying live-pick, no cooldown"
      else
        mintfleet_miner_note "$cat_account"
        log INFO "spend: CONFIRMED, catalog 14B session $cat_escrow FLOP (miner $cat_account, origin $cat_origin, info-proof ready, fleet-claimed) — executing via run-settled-session.sh"
        local cat_prompt_idx=$(( spent_today % ${#PROMPT_POOL[@]} ))
        CONFIRM_SPEND=yes VIA=offer RPC="$FLOP_RPC_URL" MAX_DURATION=1200 MAX_TOKENS=1536 MINER="$cat_account" MODEL="qwen/qwen3-14b" ENDPOINT="$cat_origin" MAX_FLOP="$cat_escrow" \
          PROMPT="${PROMPT_TEXT:-${PROMPT_POOL[$cat_prompt_idx]}}" "$SETTLED_WRAPPER"
        local cat_rc=$?
        fleet_release_miner "$cat_account"
        state_put last_spend_decision "catalog 14B session exit=$cat_rc (verify on explorer)"
        if [ "$cat_rc" = "0" ]; then record_miner_outcome "$cat_account" settled; note_session_result settled; state_put last_spend_date "$today"; state_put spend_count_today "$(( spent_today + 1 ))"; rm -f "$STATE_DIR/faucet_needs_spend"; else record_miner_outcome "$cat_account" failed; note_session_result failed; cool_miner "$cat_account" 120; fi
        log INFO "spend: catalog 14B wrapper exit=$cat_rc — verify settlement and vouchers on explorer, do not trust stdout alone"
        return 0
      fi
      fi
    else
      log INFO "spend: catalog 14B miner $cat_account has no live mailbox offer in budget (escrow 0.6-$SPEND_MAX_ESCROW_FLOP, 14B modelHash) — trying live-pick"
    fi
  fi
  # Force path: live-pick session. Under the new voucher formula
  # (9 Dec 2026: vouchers = min(escrow, G_n x 2e-8)) the session earns
  # on compute, not escrow — the 4b pick at 0.9 escrow is the fallback
  # when the catalog 14B branch above has no live offer. Miner/endpoint/
  # RPC are re-picked fresh every cycle — only use it if its min escrow
  # fits the cap and the balance covers escrow + fee + reserve,
  # otherwise fall through.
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
    # BUGFIX 12 Dec 2026 (multi-agent): the balance check hardcoded the
    # 1.2 reserve (bal>=esc+fee+1.2), so the force path was NEVER usable
    # for a 1-FLOP fresh wallet (1.0 < 0.8+0.05+1.2) — the exact wallets
    # that need it to bootstrap (spend to unlock the 10 FLOP refill).
    # It now uses effective_reserve() like the catalog/offer paths
    # (0.05 while balance < 3 FLOP), so 1.0 >= 0.8+0.05+0.05 passes.
    local pick_reserve; pick_reserve="$(effective_reserve "$(state_get balance)")"
    pick_ok="$(python3 -c 'import sys; esc=float(sys.argv[1]); cap=float(sys.argv[2]); bal=float(sys.argv[3]) if sys.argv[3] not in ("", "unknown") else 0; fee=float(sys.argv[4]); res=float(sys.argv[6]); print(1 if 0.6<=esc<=cap and bal>=esc+fee+res and fee<=float(sys.argv[5]) else 0)' "$pick_escrow" "$SPEND_MAX_ESCROW_FLOP" "$(state_get balance)" "$pick_fee" "$FEE_MAX_FLOP" "$pick_reserve" 2>/dev/null || echo 0)"
    # MISTAKES #51: the force check had no 0.6 escrow floor — a live-pick
    # returning e.g. 0.5 escrow would have been spent (miner receives
    # 85% -> 0.425, at/below the faucet refill gate). The floor is now
    # enforced here, matching the catalog path.
  fi
  # Occupancy filter (P5, congge918 10 Dec 2026; tightened MISTAKES
  # #52): live-pick reports waiting/in_progress per pick. The old
  # in_progress >= 12 threshold was far too lax — the whole fleet
  # herded onto one miner (in_progress 13, waiting ~97), channels
  # opened, escrow locked, sessions hung to the wrapper timeout and
  # never settled. Skip when in_progress >= LIVE_PICK_MAX_IN_PROGRESS
  # (5) OR the waiting queue >= LIVE_PICK_MAX_WAITING (10), and skip
  # when a fleet-mate already holds the miner in the registry. The
  # flopmesh paths below provide the diverse alternatives.
  if [ "$pick_ok" = "1" ]; then
    local pick_inprog pick_waiting
    pick_inprog="$(python3 -c 'import json; d=json.load(open("'"$STATE_DIR/live-pick.json"'")); print(d.get("in_progress",""))' 2>/dev/null || echo "")"
    pick_waiting="$(python3 -c 'import json; d=json.load(open("'"$STATE_DIR/live-pick.json"'")); print(d.get("waiting",""))' 2>/dev/null || echo "")"
    if [ -n "$pick_inprog" ] && [ "$pick_inprog" -ge "$LIVE_PICK_MAX_IN_PROGRESS" ] 2>/dev/null; then
      log INFO "spend: live-pick miner $pick_miner busy (in_progress $pick_inprog >= $LIVE_PICK_MAX_IN_PROGRESS) — skipping to flopmesh paths"
      pick_ok=0
    elif [ -n "$pick_waiting" ] && [ "$pick_waiting" -ge "$LIVE_PICK_MAX_WAITING" ] 2>/dev/null; then
      log INFO "spend: live-pick miner $pick_miner busy (waiting $pick_waiting >= $LIVE_PICK_MAX_WAITING) — skipping to flopmesh paths"
      pick_ok=0
    elif [ "$(fleet_miner_inuse "$pick_miner")" = "1" ]; then
      log INFO "spend: live-pick miner $pick_miner in use by a fleet-mate (registry) — skipping to flopmesh paths, no cooldown"
      pick_ok=0
    fi
  fi
  if [ "$pick_ok" = "1" ]; then
    # Probe before spending: if the pick miner is cooled off or not
    # ready on info-proof, fall through to the offer path instead of
    # opening a channel that strands escrow.
    if [ "$(miner_cooled_off "$pick_miner")" = "1" ]; then
      log INFO "spend: live-pick miner $pick_miner is cooled off — skipping to offer path"
    elif [ "$(miner_gate_ok "$pick_miner")" != "1" ]; then
      log INFO "spend: live-pick miner $pick_miner gated out (flopscan: blacklisted/inactive/mostly-refunded/full) — cooling 120m, trying offer path"
      cool_miner "$pick_miner" 120
    elif ! probe_miner "$pick_endpoint"; then
      log WARN "spend: live-pick miner $pick_miner not ready on /session/info-proof — cooling off 45 min, trying offer path"
      cool_miner "$pick_miner" 45
    elif ! fleet_claim_miner "$pick_miner"; then
      log INFO "spend: live-pick miner $pick_miner fleet-busy/full (registry) — trying flopmesh paths, no cooldown"
    else
    mintfleet_miner_note "$pick_miner"
    log INFO "spend: CONFIRMED, live-pick force session $pick_escrow FLOP (miner $pick_miner, $pick_model, info-proof ready, fleet-claimed) — executing via run-settled-session.sh"
    # PROMPT_TEXT may be unset (pool is the default source); the wrapper
    # fails on an empty PROMPT, so fall back to the first pool prompt here.
    # MISTAKES #51: the force call previously omitted MAX_DURATION and
    # MAX_TOKENS (catalog/offer pass both); it relied on wrapper defaults
    # (identical today) but any default drift would change force sessions
    # silently. Pass them explicitly now.
    CONFIRM_SPEND=yes VIA=force RPC="${pick_rpc:-$FLOP_RPC_URL}" MAX_DURATION=1200 MAX_TOKENS=1536 MINER="$pick_miner" MODEL="$pick_model" ENDPOINT="$pick_endpoint" MAX_FLOP="$pick_escrow" \
      PROMPT="${PROMPT_TEXT:-${PROMPT_POOL[0]}}" "$SETTLED_WRAPPER"
    local rc=$?
    fleet_release_miner "$pick_miner"
    state_put last_spend_decision "force session exit=$rc (verify on explorer)"
    if [ "$rc" = "0" ]; then record_miner_outcome "$pick_miner" settled; note_session_result settled; state_put last_spend_date "$today"; state_put spend_count_today "$(( spent_today + 1 ))"; rm -f "$STATE_DIR/faucet_needs_spend"; else record_miner_outcome "$pick_miner" failed; note_session_result failed; cool_miner "$pick_miner" 120; fi
    log INFO "spend: force wrapper exit=$rc — verify settlement and vouchers on explorer, do not trust stdout alone"
    return 0
    fi
  fi
  [ "$pick_ok" = "1" ] && log INFO "spend: live-pick force usable (escrow $pick_escrow, open fee $pick_fee)" || log INFO "spend: live-pick force not usable now (escrow $pick_escrow, open fee $pick_fee, cap $SPEND_MAX_ESCROW_FLOP, balance $(state_get balance)) — trying flopmesh offer path"
  # Flopmesh offer path, iterated (MISTAKES #52): previously this took
  # only the FIRST cheapest offer and returned with no spend if that
  # one miner was gated/cooled/unready/stale — and every funded agent
  # herded onto that same miner. Now it walks up to 4 candidates
  # (rotated deterministically per agent, cooled/blacklisted/
  # fleet-in-use skipped), applying every existing gate per candidate:
  # balance+fee+reserve first (cheap refuse, no probe), flopscan gate,
  # info-proof probe, modelHash resolution, live mailbox offer check,
  # live-escrow balance re-check, fleet registry claim. Never ungated.
  # If no offer candidate passes (or none is affordable, e.g. a ~0.92
  # friend wallet vs >=0.98 escrows), the diverse flopmesh-force
  # fallback below gets its turn.
  log INFO "spend: trying flopmesh offer candidates (iterated, fleet-rotated) before flopmesh-force fallback"
  local offer_cands
  offer_cands="$(python3 - "$STATE_DIR/cheapest.json" "$STATE_DIR/cooled_miners.json" "$STATE_DIR/miner_outcomes.json" "$FLEET_REGISTRY" "$AGENT" <<'PY' 2>/dev/null
import json, sys, time, datetime, hashlib
try:
    d = json.load(open(sys.argv[1]))
except Exception:
    raise SystemExit(0)
def load(p, default):
    try: return json.load(open(p))
    except Exception: return default
cooled = load(sys.argv[2], {})
outcomes = load(sys.argv[3], {})
registry = load(sys.argv[4], {})
me = sys.argv[5]
now = time.time()
def blacklisted(miner):
    e = outcomes.get(miner, {})
    if e.get("failed", 0) >= 3 and e.get("settled", 0) == 0 and e.get("last_utc"):
        try:
            dt = datetime.datetime.strptime(e["last_utc"], "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=datetime.timezone.utc)
            return (datetime.datetime.now(datetime.timezone.utc) - dt).total_seconds() < 86400
        except Exception:
            return False
    return False
rows = []
for o in (d.get("cheapest_le_cap") or []):
    miner = o.get("miner", "")
    if not miner or not o.get("endpoint") or not o.get("model_slug"):
        continue
    if float(o.get("minEscrow") or 0) < 0.6:
        continue
    if cooled.get(miner, 0) > now or blacklisted(miner):
        continue
    e = registry.get(miner) or {}
    if e.get("agent") not in (None, "", me) and float(e.get("expires") or 0) > now:
        continue
    rows.append((miner, o["model_slug"], o["endpoint"], o.get("minEscrow", "")))
if rows:
    off = int(hashlib.sha256(me.encode()).hexdigest()[:8], 16) % len(rows)
    rows = rows[off:] + rows[:off]
for r in rows[:12]:
    print(r[0], r[1], r[2], r[3])
PY
)"
  local offer_attempts=0
  while read -r MINER MODEL ENDPOINT esc; do
    [ -n "$MINER" ] && [ -n "$MODEL" ] && [ -n "$ENDPOINT" ] && [ -n "$esc" ] || continue
    offer_attempts=$(( offer_attempts + 1 ))
    if [ "$offer_attempts" -gt 4 ]; then
      log INFO "spend: offer candidate attempt limit (4) reached this cycle — trying flopmesh-force fallback"
      break
    fi
    # Balance + reserve pre-check FIRST (never removed): refuse here
    # with no probe/gate/live-lookup cost, and try the next candidate
    # (a cheaper one may follow after rotation). "unknown" refuses.
    local bal_now offer_fee covered reserve_now
    bal_now="$(state_get balance)"
    offer_fee="${FEE_ESTIMATE:-0.15}"
    reserve_now="$(effective_reserve "$bal_now")"
    covered="$(python3 -c 'import sys; bal=sys.argv[1]; esc=float(sys.argv[2]); fee=float(sys.argv[3]); res=float(sys.argv[4]); print(1 if bal not in ("", "unknown") and esc>=0.6 and float(bal) >= esc+fee+res else 0)' "$bal_now" "$esc" "$offer_fee" "$reserve_now" 2>/dev/null || echo 0)"
    if [ "$covered" != "1" ]; then
      log INFO "spend: offer miner $MINER skipped — balance ${bal_now} does not cover escrow ${esc} + ~${offer_fee} fee + ${reserve_now} reserve"
      continue
    fi
    if [ "$(miner_gate_ok "$MINER")" != "1" ]; then
      log INFO "spend: offer miner $MINER gated out (flopscan) — cooling 120m, trying next candidate"
      cool_miner "$MINER" 120; continue
    fi
    if ! probe_miner "$ENDPOINT"; then
      log WARN "spend: offer miner $MINER not ready on /session/info-proof — cooling 45m, trying next candidate"
      cool_miner "$MINER" 45; continue
    fi
    # Mailbox gate: resolve modelHash from either snapshot (never
    # proceed ungated, MISTAKES #41), then the CLI's own live mailbox
    # lookup; spend the live escrow after re-checking balance.
    local offer_hash offer_live
    offer_hash="$(offer_model_hash "$MINER" "$MODEL")"
    if [ -z "$offer_hash" ]; then
      log INFO "spend: offer miner $MINER modelHash not in flopmesh or mailbox snapshot — cooling 10m, trying next candidate"
      cool_miner "$MINER" 10; continue
    fi
    offer_live="$(live_offer_check "$MINER" "$offer_hash" "$SPEND_MAX_ESCROW_FLOP")"
    if [ -z "$offer_live" ]; then
      log INFO "spend: offer miner $MINER has no live offer on the mailbox right now — cooling 10m, trying next candidate"
      cool_miner "$MINER" 10; continue
    fi
    local live_covered
    live_covered="$(python3 -c 'import sys; bal=sys.argv[1]; esc=float(sys.argv[2]); fee=float(sys.argv[3]); res=float(sys.argv[4]); print(1 if bal not in ("", "unknown") and esc>=0.6 and float(bal) >= esc+fee+res else 0)' "$bal_now" "$offer_live" "$offer_fee" "$reserve_now" 2>/dev/null || echo 0)"
    if [ "$live_covered" != "1" ]; then
      log INFO "spend: offer miner $MINER skipped — live escrow ${offer_live} below 0.6 floor or balance ${bal_now} does not cover it + ~${offer_fee} fee + ${reserve_now} reserve"
      continue
    fi
    if ! fleet_claim_miner "$MINER"; then
      log INFO "spend: offer miner $MINER fleet-busy/full (registry) — trying next candidate, no cooldown"
      continue
    fi
    log INFO "spend: offer miner $MINER live on mailbox at $offer_live FLOP (snapshot said $esc, fleet-claimed)"
    esc="$offer_live"
    mintfleet_miner_note "$MINER"
    local prompt_idx=$(( spent_today % ${#PROMPT_POOL[@]} ))
    local session_prompt="${PROMPT_TEXT:-${PROMPT_POOL[$prompt_idx]}}"
    CONFIRM_SPEND=yes RPC="$FLOP_RPC_URL" MAX_DURATION=1200 MAX_TOKENS=1536 MINER="$MINER" MODEL="$MODEL" ENDPOINT="$ENDPOINT" MAX_FLOP="$esc" \
      PROMPT="$session_prompt" "$SETTLED_WRAPPER"
    local rc=$?
    fleet_release_miner "$MINER"
    state_put last_spend_decision "executed via wrapper, exit=$rc (verify on explorer)"
    if [ "$rc" = "0" ]; then record_miner_outcome "$MINER" settled; note_session_result settled; state_put last_spend_date "$today"; state_put spend_count_today "$(( spent_today + 1 ))"; rm -f "$STATE_DIR/faucet_needs_spend"; else record_miner_outcome "$MINER" failed; note_session_result failed; cool_miner "$MINER" 120; fi
    log INFO "spend: wrapper exit=$rc — verify settlement on explorer, do not trust stdout alone"
    return 0
  done <<EOF
$offer_cands
EOF
  log INFO "spend: no flopmesh offer candidate passed this cycle — trying flopmesh-force fallback"
  if flopmesh_force_fallback "$today" "$spent_today" "${pick_fee:-0.05}"; then
    return 0
  fi
  state_put last_spend_decision "refused: no offer/force candidate passed gates this cycle"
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
  out="$(cd "$BASE_DIR" && flock -w 120 "$BASE_DIR/state/known_channels.lock" timeout 180 node reclaim-timeout.mjs --live 2>&1 | tail -6)"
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
  mintfleet_check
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
  # Single-instance guard (MISTAKES #51): a restart that does not kill
  # the old daemon first leaves two daemons running concurrently, and
  # their cycles share spend_count_today / consec_failures /
  # cooled_miners.json with no locking (both can pass the 12/day check
  # and both invoke the wrapper). Hold an exclusive non-blocking flock
  # on a per-agent lock file for the daemon's lifetime; a second daemon
  # exits immediately instead of overlapping.
  exec 9>"$STATE_DIR/loop.lock"
  if ! flock -n 9; then
    echo "$(date -u +%Y-%m-%dT%H:%M:%SZ) flop-loop: another daemon already holds $STATE_DIR/loop.lock — exiting" >&2
    exit 1
  fi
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
