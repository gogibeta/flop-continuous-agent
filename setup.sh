#!/usr/bin/env bash
# ============================================================
# FLOP Rust fleet — turnkey setup (multi-wallet, AGENT_COUNT agents)
# Long setup? Run in tmux with logging:
#   tmux new -s flop-setup 'bash setup.sh 2>&1 | tee setup.log'
#
#   cp .env.example .env   # fill dashboard password + any keys
#   bash setup.sh          # everything else is automatic
#
# After setup the Rust daemon (flop-fleetd) runs the whole fleet:
# faucet claims (native Rust signing), fee-dip sniper, voucher
# sessions via the official @flop-labs/cli, reclaim, watchdog and
# the password-protected dashboard. Fresh wallets are generated
# for any agent whose key fields are left empty in .env — exactly
# how friend agents are created.
#
# Idempotent: existing keystores/state are never overwritten.
# Dry test:  SETUP_DRY_RUN=1 FLEET_ROOT=/tmp/flop-test bash setup.sh
# ============================================================
set -euo pipefail
cd "$(dirname "$0")"
REPO="$PWD"

# .env provides defaults; variables already set in the environment win
# (so SETUP_DRY_RUN=1 FLEET_ROOT=/tmp/x bash setup.sh stays in /tmp).
# Associative preset map: values with spaces (a dashboard
# password, an HMS key) must survive the .env round-trip intact;
# the old space-joined string truncated them at the first space.
declare -A _PRESET=()
for _v in FLEET_ROOT AGENT_COUNT DASHBOARD_PASSWORD DASHBOARD_PORT DASHBOARD_PUBLIC_PORT FLOP_RPC_URL FLOP_RPC_URLS SKIP_BUILD HMS_API_KEY HMS_BASE_URL HMS_MODEL BITLLM_BASE_URL BITLLM_API_KEY BITLLM_MODELS; do
  _PRESET[$_v]=${!_v:-}
done
if [ -f .env ]; then set -a; # shellcheck disable=SC1091
  . ./.env; set +a; fi
for _v in "${!_PRESET[@]}"; do
  [ -n "${_PRESET[$_v]}" ] && printf -v "$_v" '%s' "${_PRESET[$_v]}"
done

FLEET_ROOT="${FLEET_ROOT:-/opt}"
AGENT_COUNT="${AGENT_COUNT:-10}"
DASHBOARD_PORT="${DASHBOARD_PORT:-8080}"
DASHBOARD_PUBLIC_PORT="${DASHBOARD_PUBLIC_PORT:-27117}"
FLOP_RPC_URL="${FLOP_RPC_URL:-wss://flop-testnet-rpc.publicnode.com}"
DRY="${SETUP_DRY_RUN:-}"
BIN_DIR="$FLEET_ROOT/flop-rust"
BIN="$BIN_DIR/flop-fleetd"

say() { printf '\n== %s ==\n' "$*"; }
die() { echo "ERROR: $*" >&2; exit 1; }

[ "$AGENT_COUNT" -ge 1 ] && [ "$AGENT_COUNT" -le 99 ] || die "AGENT_COUNT must be 1-99"
if [ -z "$DRY" ]; then
  [ -n "${DASHBOARD_PASSWORD:-}" ] || die "set DASHBOARD_PASSWORD in .env"
  case "$DASHBOARD_PASSWORD" in PLACE_YOUR*) die "replace the placeholder DASHBOARD_PASSWORD in .env";; esac
  for c in tmux node npm python3 curl; do
    command -v "$c" >/dev/null || die "missing prerequisite: $c (install it, then re-run)"
  done
  # Rust musl build needs a C linker + musl tools; fail clearly
  # here instead of a cryptic linker error mid-build.
  if [ -z "${SKIP_BUILD:-}" ]; then
    (command -v cc >/dev/null || command -v gcc >/dev/null) || die "missing C compiler (cc/gcc). Debian/Ubuntu: apt install build-essential musl-tools pkg-config"
    command -v pkg-config >/dev/null || die "missing pkg-config. Debian/Ubuntu: apt install build-essential musl-tools pkg-config"
    command -v musl-gcc >/dev/null || echo "WARN: musl-gcc not found — build may fall back to glibc target. Debian/Ubuntu: apt install musl-tools"
  fi
fi

agent_dir() { if [ "$1" -eq 1 ]; then echo "$FLEET_ROOT/flop-agent"; else printf '%s/flop-agent-%02d' "$FLEET_ROOT" "$1"; fi; }

# ---------- 1. Build the Rust daemon ----------
say "Rust daemon"
mkdir -p "$BIN_DIR"
if [ -n "$DRY" ]; then
  echo "dry-run: skipping build (expecting binary at $BIN or FLEETD_BIN)"
  [ -n "${FLEETD_BIN:-}" ] && cp "$FLEETD_BIN" "$BIN" && chmod +x "$BIN" || true
elif [ -n "${SKIP_BUILD:-}" ]; then
  [ -x "$BIN" ] || die "SKIP_BUILD set but no binary at $BIN"
  echo "using prebuilt $BIN"
else
  if ! command -v cargo >/dev/null; then
    echo "installing Rust via rustup (user-local)…"
    curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal
    # shellcheck disable=SC1091
    . "$HOME/.cargo/env"
  fi
  ( cd agent/rust-fleet
    if rustup target add x86_64-unknown-linux-musl 2>/dev/null; then
      cargo build --release --target x86_64-unknown-linux-musl
      cp target/x86_64-unknown-linux-musl/release/flop-fleetd "$BIN"
    else
      cargo build --release
      cp target/release/flop-fleetd "$BIN"
    fi )
  chmod +x "$BIN"
fi
[ -x "$BIN" ] && "$BIN" self-test --root "$FLEET_ROOT" --staging >/dev/null 2>&1 || true

# ---------- 2. Official FLOP CLI (session-open bridge) ----------
say "Official @flop-labs/cli 0.13.0 (SDK 0.18.0, runtime 1014058)"
A1="$(agent_dir 1)"; mkdir -p "$A1/cli"
CLI="$A1/cli/node_modules/.bin/flop"
# Runtime 1014058 is only admitted by CLI 0.13.0 / SDK 0.18.0
# (21 Dec release; older pins refuse RUNTIME_INCOMPATIBLE and
# silently zero earning, #121); upgrade in place when the pin
# differs — NEVER downgrade a newer install to an older pin.
# Agent
# dirs symlink cli/ + claim-deps/ from agent-01, so one install
# covers the fleet. Read-only canary after install: flop --version.
CLI_PIN="0.13.0"; SDK_PIN="0.18.0"
cli_installed_ver() { python3 -c "import json,sys;print(json.load(open(sys.argv[1]))['version'])" "$A1/cli/node_modules/@flop-labs/cli/package.json" 2>/dev/null || echo none; }
sdk_installed_ver() { python3 -c "import json,sys;print(json.load(open(sys.argv[1]))['version'])" "$A1/cli/node_modules/@flop-labs/sdk/package.json" 2>/dev/null || echo none; }
if [ -n "$DRY" ]; then
  echo "dry-run: skipping npm install (pin cli@$CLI_PIN sdk@$SDK_PIN)"
elif [ "$(cli_installed_ver)" != "$CLI_PIN" ] || [ "$(sdk_installed_ver)" != "$SDK_PIN" ]; then
  echo "upgrading @flop-labs/cli $(cli_installed_ver) -> $CLI_PIN (sdk $(sdk_installed_ver) -> $SDK_PIN)"
  ( cd "$A1/cli" && npm init -y >/dev/null 2>&1 && npm install --no-audit --no-fund "@flop-labs/cli@$CLI_PIN" )
  [ "$(cli_installed_ver)" = "$CLI_PIN" ] || die "CLI pin mismatch after install: $(cli_installed_ver) != $CLI_PIN"
  [ "$(sdk_installed_ver)" = "$SDK_PIN" ] || die "SDK pin mismatch after install: $(sdk_installed_ver) != $SDK_PIN"
  "$CLI" --version || true
fi
# claim-deps: polkadot libs for reclaim/find-channel fallback bridges
mkdir -p "$A1/claim-deps"
if [ -z "$DRY" ] && [ ! -d "$A1/claim-deps/node_modules/@polkadot" ]; then
  ( cd "$A1/claim-deps" && npm init -y >/dev/null 2>&1 && npm install --no-audit --no-fund @polkadot/api@14 @polkadot/keyring@14.0.3 @polkadot/util-crypto )
fi
[ -n "$DRY" ] || [ -x "$CLI" ] || die "CLI install failed: $CLI not executable"

# ---------- 3. Per-agent dirs, keys, scripts, config ----------
did_from_ss58() {
python3 - "$1" << 'PY'
import sys
B58="123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"
def dec(s):
    n=0
    for c in s: n=n*58+B58.index(c)
    b=n.to_bytes((n.bit_length()+7)//8,"big")
    return b"\x00"*(len(s)-len(s.lstrip("1")))+b
def enc(b):
    n=int.from_bytes(b,"big"); s=""
    while n>0: n,r=divmod(n,58); s=B58[r]+s
    return "1"*(len(b)-len(b.lstrip(b"\x00")))+s
pub=dec(sys.argv[1])[1:33]
print("did:key:z"+enc(bytes([0xed,0x01])+pub))
PY
}

for N in $(seq 1 "$AGENT_COUNT"); do
  NN=$(printf '%02d' "$N"); D="$(agent_dir "$N")"
  say "agent-$NN ($D)"
  mkdir -p "$D/keys" "$D/state" "$D/logs" "$D/sessions" "$D/dashboard"
  chmod 700 "$D/keys"
  KS="$D/keys/agent-$NN.json"; PW_FILE="$D/keys/.password"
  eval "CAP_IN=\${AGENT_${NN}_ESCROW_CAP_FLOP:-}"
  AGENT_CAP="${CAP_IN:-${SPEND_MAX_ESCROW_FLOP:-2.5}}"
  python3 -c "import sys; v=float(sys.argv[1]); sys.exit(0 if 0.5 <= v <= 27.0 else 1)" "$AGENT_CAP" \
    || die "AGENT_${NN}_ESCROW_CAP_FLOP must be 0.5-27.0, got $AGENT_CAP"
  eval "SDK_MULT_IN=\${AGENT_${NN}_SDK_MAX_MULT:-}"
  AGENT_SDK_MULT="${SDK_MULT_IN:-85}"
  python3 -c "import sys; v=float(sys.argv[1]); sys.exit(0 if 0 < v <= 110 else 1)" "$AGENT_SDK_MULT" \
    || die "AGENT_${NN}_SDK_MAX_MULT must be (0,110], got $AGENT_SDK_MULT"
  eval "SDK_FEE_IN=\${AGENT_${NN}_SDK_FEE_MAX_FLOP:-}"
  AGENT_SDK_FEE="${SDK_FEE_IN:-1.0}"
  python3 -c "import sys; v=float(sys.argv[1]); sys.exit(0 if 0 < v <= 1.38 else 1)" "$AGENT_SDK_FEE" \
    || die "AGENT_${NN}_SDK_FEE_MAX_FLOP must be (0,1.38], got $AGENT_SDK_FEE"
  # Wallet lifecycle (17 Dec 2026): funded-sdk approval, default 0.
  # Balance alone NEVER grants SDK/cap/110x; set 1 only for an
  # agent a human has approved (live fleet: agent-01/06 only).
  eval "APPROVED_IN=\${AGENT_${NN}_FUNDED_SDK_APPROVED:-}"
  AGENT_APPROVED="${APPROVED_IN:-0}"
  case "$AGENT_APPROVED" in 0|1) ;; *) die "AGENT_${NN}_FUNDED_SDK_APPROVED must be 0 or 1, got $AGENT_APPROVED";; esac
  # Attempts/day: default 24; override up to 200 all agents
  # (user override 17 Dec 2026; fee-loss/breaker/balance bind).
  eval "ATT_IN=\${AGENT_${NN}_MAX_SPENDS_PER_DAY:-}"
  AGENT_ATTEMPTS="${ATT_IN:-${MAX_SPENDS_PER_DAY:-24}}"
  ATT_MAX=200
  python3 -c "import sys; v=int(sys.argv[1]); sys.exit(0 if 1 <= v <= int(sys.argv[2]) else 1)" "$AGENT_ATTEMPTS" "$ATT_MAX" \
    || die "AGENT_${NN}_MAX_SPENDS_PER_DAY must be 1-$ATT_MAX, got $AGENT_ATTEMPTS"
  eval "PAR_IN=\${AGENT_${NN}_MAX_PARALLEL_SESSIONS:-}"
  AGENT_PAR="${PAR_IN:-1}"
  case "$AGENT_PAR" in 1|2|3|4|5|6) ;; *) die "AGENT_${NN}_MAX_PARALLEL_SESSIONS must be 1-6 (funded<=6, friends auto<=3 in daemon), got $AGENT_PAR";; esac
  eval "KS_IN=\${AGENT_${NN}_KEYSTORE_FILE:-}"
  eval "PW_IN=\${AGENT_${NN}_PASSWORD:-}"

  GENERATED_FRESH=""
  if [ -f "$KS" ]; then
    echo "keystore exists — keeping it (never overwritten)"
  elif [ -n "$KS_IN" ]; then
    [ -f "$KS_IN" ] || die "AGENT_${NN}_KEYSTORE_FILE not found: $KS_IN"
    [ -n "$PW_IN" ] || die "AGENT_${NN}_PASSWORD required with imported keystore"
    cp "$KS_IN" "$KS"; printf '%s' "$PW_IN" > "$PW_FILE"
    echo "imported keystore from .env"
  elif [ -n "$DRY" ]; then
    cp agent/rust-fleet/fixtures/throwaway-keystore.json "$KS"
    printf 'dry-run-dummy' > "$PW_FILE"
    GENERATED_FRESH=1
    echo "dry-run: dummy throwaway keystore"
  else
    PW=$(head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \n')
    printf '%s' "$PW" > "$PW_FILE"
    FLOP_PW="$PW" "$CLI" keys generate --type ed25519 --name "flop-agent-$NN" \
      --out "$KS" --password-env FLOP_PW --json >/dev/null
    GENERATED_FRESH=1
    echo "generated fresh ed25519 wallet"
  fi
  chmod 600 "$KS" "$PW_FILE"

  # identity: SS58 from keystore, DID derived (ed25519 did:key)
  if [ ! -f "$D/keys/.identity" ]; then
    if [ -n "$DRY" ]; then
      ADDR=$(python3 -c "import json;print(json.load(open('$KS'))['address'])")
    else
      ADDR=$("$CLI" keys inspect "$KS" 2>/dev/null | awk '/address/{print $2}')
    fi
    [ -n "$ADDR" ] || die "could not read address from $KS"
    printf '%s\n%s\n' "$ADDR" "$(did_from_ss58 "$ADDR")" > "$D/keys/.identity"
    chmod 600 "$D/keys/.identity"
    echo "identity: $ADDR"
  fi
  ADDR=$(sed -n 1p "$D/keys/.identity"); DID=$(sed -n 2p "$D/keys/.identity")

  # bridge scripts the daemon shells out to (session open, dashboard
  # generation, reclaim fallback) — identity placeholders filled in
  for f in run-settled-session.sh run-session-sdk.mjs run-session-sdk-multi.mjs prompt-gen.mjs reclaim-timeout.mjs \
           claim-async-faucet.mjs find-channel-by-tx.mjs; do
    [ -f "agent/bridges/$f" ] && cp "agent/bridges/$f" "$D/$f"
  done
  cp frontend/dashboard.py "$D/dashboard.py"
  # Bridges are generic: identity comes from keys/.identity + env
  # at runtime (no placeholder sed — stale copies can't point at
  # another agent). Only the keystore filename is per-agent.
  sed -i "s/agent-01\.json/agent-$NN.json/g" "$D"/*.sh "$D"/*.mjs "$D"/*.py 2>/dev/null || true
  eval "NAME_IN=\${AGENT_${NN}_NAME:-}"
  if [ -n "$NAME_IN" ] && [ ! -f "$D/state/agent_name" ]; then
    printf '%s\n' "$NAME_IN" > "$D/state/agent_name"
    echo "agent_name: $NAME_IN"
  fi
  chmod +x "$D"/*.sh 2>/dev/null || true

  # shared CLI + proxy list (symlinks, saves ~250MB/agent)
  [ "$N" -eq 1 ] || ln -sfn "$A1/cli" "$D/cli"
  [ "$N" -eq 1 ] || ln -sfn "$A1/claim-deps" "$D/claim-deps"
  [ "$N" -eq 1 ] || ln -sfn "$A1/proxies.txt" "$D/proxies.txt"

  # mode flags: native faucet signing, reclaim shadow (live parity);
  # low-balance bootstrap on for fresh wallets
  [ -f "$D/state/faucet_native_mode" ] || echo native > "$D/state/faucet_native_mode"
  [ -f "$D/state/reclaim_native_mode" ] || echo shadow > "$D/state/reclaim_native_mode"
  [ -f "$D/state/session_open_mode" ] || echo cli > "$D/state/session_open_mode"
  # Auto-escalation ladder DEFAULT every agent (18 Dec 2026,
  # MISTAKES #95): flag auto = persisted rung in
  # state/escalation.json (default rung0; clean settle steps
  # up, settle-fail -2, turn-fail -1). Explicit canaryN/onN
  # and off remain manual overrides. Existing flag is never
  # overwritten by setup re-runs.
  [ -f "$D/state/multi_turn_mode" ] || echo auto > "$D/state/multi_turn_mode"
  touch "$D/state/low_balance_enabled"  # bootstrap path; inert once refill unlocks
  # Onboarding (17 Dec 2026): a FRESH generated wallet (never an
  # imported/existing one) starts onboarding_stage=starter — first
  # session bootstrap-sized (0.5 floor / 0.6 prefer, CLI) until
  # first settle, then auto BalanceMode by balance. Starter grant
  # (5 FLOP) is first-time zero-balance only. Stuck wallets are
  # KEPT, never deleted/replaced (docs/SETUP.md lifecycle rules).
  if [ -n "$GENERATED_FRESH" ] && [ ! -f "$D/state/onboarding_stage" ]; then
    echo starter > "$D/state/onboarding_stage"
    echo "onboarding_stage=starter (fresh wallet; graduates on first settle)"
  fi

  # per-agent env the daemon reads (run-loop.sh exports)
  cat > "$D/run-loop.sh" <<EOF
#!/usr/bin/env bash
# agent-$NN env — generated by setup.sh from .env; edit .env + re-run setup.
export FLOP_DIR=$D
export AGENT=$ADDR
export DID=$DID
export KEYSTORE=$KS
export PASSWORD_FILE=$PW_FILE
export CLI=$A1/cli/node_modules/.bin/flop
export CONFIRM_SPEND=${CONFIRM_SPEND:-yes}
export MAX_SPENDS_PER_DAY=$AGENT_ATTEMPTS
export SPEND_MAX_ESCROW_FLOP=$AGENT_CAP
export MIN_FREE_RESERVE_FLOP=${MIN_FREE_RESERVE_FLOP:-1.2}
export FEE_MAX_FLOP=${FEE_MAX_FLOP:-1.0}
export SDK_MAX_MULT=$AGENT_SDK_MULT
export SDK_FEE_MAX_FLOP=$AGENT_SDK_FEE
export FUNDED_SDK_APPROVED=$AGENT_APPROVED
export MAX_PARALLEL_SESSIONS=$AGENT_PAR
export FLOP_RPC_URL=$FLOP_RPC_URL
export FLOP_RPC_URLS=${FLOP_RPC_URLS:-}
export AGENT_COUNT=$AGENT_COUNT
cd $D || exit 1
exec $BIN run --root $FLEET_ROOT --confirm-spend "\$@"
EOF
  chmod +x "$D/run-loop.sh"
done

# ---------- 4. Proxies (faucet-claim only, optional) ----------
say "Proxies"
# format: user:pass@host:port per line, NO scheme, no comment lines
# (daemon does no comment filtering)
if [ -n "${PROXIES_FILE:-}" ] && [ -f "${PROXIES_FILE:-}" ]; then
  grep -vE '^\s*(#|$)' "$PROXIES_FILE" | sed 's|^https\?://||' > "$A1/proxies.txt" || true
elif [ -n "${PROXIES:-}" ]; then
  printf '%s\n' "$PROXIES" | grep -vE '^\s*(#|$)' | sed 's|^https\?://||' > "$A1/proxies.txt" || true
elif [ ! -f "$A1/proxies.txt" ]; then
  : > "$A1/proxies.txt"; echo "none configured — direct IP only"
fi
chmod 600 "$A1/proxies.txt"

# ---------- 5. Dashboard password hash ----------
say "Dashboard auth"
if [ -n "$DRY" ]; then
  python3 - "$A1/.dashboard_pw_hash" "dry-run-password" << 'PY'
import hashlib, secrets, sys
salt = secrets.token_hex(8)
open(sys.argv[1], "w").write(f"{salt}${hashlib.sha256((salt+sys.argv[2]).encode()).hexdigest()}\n")
PY
else
  python3 - "$A1/.dashboard_pw_hash" "$DASHBOARD_PASSWORD" << 'PY'
import hashlib, secrets, sys
salt = secrets.token_hex(8)
open(sys.argv[1], "w").write(f"{salt}${hashlib.sha256((salt+sys.argv[2]).encode()).hexdigest()}\n")
PY
fi
chmod 600 "$A1/.dashboard_pw_hash"

# ---------- 6. Start scripts + launch ----------
say "Start scripts"
cp agent/rust-fleet/deploy/rollback-to-shell.sh "$BIN_DIR/" 2>/dev/null || true
# Research prompt generator env (17 Dec 2026): HMS_API_KEY from
# .env (never committed) is written to a mode-600 env file that
# start-rust.sh sources into the daemon; it flows daemon ->
# wrapper -> multi bridge via inherited env only (never argv,
# logs, or command.txt). No key / placeholder = pool prompts.
# Values are %q-quoted so any key bytes survive sourcing safely.
if [ -n "${HMS_API_KEY:-}" ]; then
  case "$HMS_API_KEY" in
    PLACE_YOUR*) HMS_API_KEY="" ;;
  esac
fi
if [ -n "${HMS_API_KEY:-}" ]; then
  {
    printf 'export HMS_API_KEY=%q\n' "$HMS_API_KEY"
    printf 'export HMS_BASE_URL=%q\n' "${HMS_BASE_URL:-https://100milionseek.top/v1}"
    printf 'export HMS_MODEL=%q\n' "${HMS_MODEL:-deepseek-v4.1-flash-free}"
    [ -n "${BITLLM_BASE_URL:-}" ] && printf 'export BITLLM_BASE_URL=%q\n' "$BITLLM_BASE_URL"
    [ -n "${BITLLM_API_KEY:-}" ] && printf 'export BITLLM_API_KEY=%q\n' "$BITLLM_API_KEY"
    [ -n "${BITLLM_MODELS:-}" ] && printf 'export BITLLM_MODELS=%q\n' "$BITLLM_MODELS"
  } > "$BIN_DIR/prompt-gen-env.sh"
  echo "prompt-gen-env.sh written (mode 600; key from .env, not printed)"
else
  printf '# No HMS_API_KEY in .env — research prompt generator off, pool prompts used.\n# Set HMS_API_KEY in .env and re-run setup.sh to enable.\n' \
    > "$BIN_DIR/prompt-gen-env.sh"
  echo "prompt-gen-env.sh placeholder (no HMS_API_KEY; pool prompts)"
fi
chmod 600 "$BIN_DIR/prompt-gen-env.sh"
cat > "$BIN_DIR/start-rust.sh" <<EOF
#!/usr/bin/env bash
# Start Rust fleet (idempotent): daemon + dashboards + watchdog.
set -u
BIN=$BIN
cd $A1 || exit 1
ensure() { tmux has-session -t "=\$1" 2>/dev/null || tmux new-session -d -s "\$1" "\$2"; }
ensure flop-rust "cd $A1 && [ -f $BIN_DIR/rpc-env.sh ] && . $BIN_DIR/rpc-env.sh; [ -f $BIN_DIR/prompt-gen-env.sh ] && . $BIN_DIR/prompt-gen-env.sh; AGENT_COUNT=$AGENT_COUNT DASHBOARD_PORT=$DASHBOARD_PORT DASHBOARD_PUBLIC_PORT=$DASHBOARD_PUBLIC_PORT CONFIRM_SPEND=yes \$BIN run --root $FLEET_ROOT --confirm-spend >> logs/flop-rust-\\\$(date -u +%F).log 2>&1"
ensure flop-dash "cd $A1 && AGENT_COUNT=$AGENT_COUNT \$BIN dashboard --root $FLEET_ROOT --port $DASHBOARD_PORT --bind 127.0.0.1 >> logs/dashboard-$DASHBOARD_PORT.log 2>&1"
ensure flop-dash-pub "cd $A1 && AGENT_COUNT=$AGENT_COUNT \$BIN dashboard --root $FLEET_ROOT --port $DASHBOARD_PUBLIC_PORT --bind 0.0.0.0 >> logs/dashboard-$DASHBOARD_PUBLIC_PORT.log 2>&1"
ensure flop-watchdog "cd $A1 && AGENT_COUNT=$AGENT_COUNT DASHBOARD_PORT=$DASHBOARD_PORT DASHBOARD_PUBLIC_PORT=$DASHBOARD_PUBLIC_PORT FLOP_RUST_MODE=1 FLOP_FLEETD_BIN=\$BIN \$BIN watchdog --execute --root $FLEET_ROOT >> logs/watchdog-rust-\\\$(date -u +%F).log 2>&1"
tmux ls 2>/dev/null | grep -E 'flop-rust|flop-dash|flop-watchdog' || true
EOF
chmod +x "$BIN_DIR/start-rust.sh"

if [ -n "$DRY" ]; then
  say "Dry-run complete"
  echo "layout under $FLEET_ROOT:"; ls "$FLEET_ROOT"
  if [ -x "$BIN" ]; then "$BIN" self-test --root "$FLEET_ROOT" --staging > /tmp/flop-selftest.txt 2>&1 || true; sed -n "1,20p" /tmp/flop-selftest.txt; grep -E "MIGRATION WARN|migration warnings" /tmp/flop-selftest.txt || echo "migration warnings: none"; else echo "(no binary — self-test skipped)"; fi
  exit 0
fi

bash "$BIN_DIR/start-rust.sh"
sleep 3
say "Verify"
CODE=$(curl -s -o /dev/null -w '%{http_code}' "http://127.0.0.1:$DASHBOARD_PORT/" || echo 000)
LCODE=$(curl -s -o /dev/null -w '%{http_code}' "http://127.0.0.1:$DASHBOARD_PORT/login" || echo 000)
echo "dashboard http://127.0.0.1:$DASHBOARD_PORT/ -> HTTP $CODE (401 = login page, no data leaked); /login -> HTTP $LCODE (200 = login form)"
"$BIN" self-test --root "$FLEET_ROOT" --staging > /tmp/flop-selftest.txt 2>&1 || true
grep -E "MIGRATION WARN|migration warnings" /tmp/flop-selftest.txt || echo "migration warnings: none (warn-only, never blocks setup)"
tmux ls | grep -E 'flop-rust|flop-dash|flop-watchdog' || true
cat <<EOF

Done. The fleet is running automatically:
  - faucet claims (native Rust signing, proxy rotation if configured)
  - fee-dip sniper + voucher sessions inside the guards
    (max ${MAX_SPENDS_PER_DAY:-24}/day, escrow cap ${SPEND_MAX_ESCROW_FLOP:-2.5} default / per-agent override, reserve ${MIN_FREE_RESERVE_FLOP:-1.2})
  - reclaim, watchdog revival, dashboard
Dashboard: http://127.0.0.1:$DASHBOARD_PORT/login  (user: flop; in-page login, Basic Auth fallback)
Add an agent later: set AGENT_COUNT higher (+ AGENT_NN_NAME) in .env and re-run setup.sh — existing agents are never overwritten.
Public port $DASHBOARD_PUBLIC_PORT — put your domain/reverse-proxy in front.
Restart anytime: bash $BIN_DIR/start-rust.sh
EOF
