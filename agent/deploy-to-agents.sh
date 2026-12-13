#!/usr/bin/env bash
# Safe deploy of a master script to all 10 FLOP agents on wowo.
# Usage: ./deploy-to-agents.sh <master-file> [agent-list]
#   master-file: e.g. continuous-agent/flop-loop.sh (relative to ~/workspace/flop-testnet)
#   agent-list: e.g. "02 03" (default: all 02-10; agent-01 gets the master as-is)
#
# WHY THIS EXISTS (MISTAKES #50): .identity is two plain lines (SS58,
# then DID), with no SS58=/DID= prefixes. A hand-rolled grep/sed deploy
# replaced agent-01 identity with empty strings on agents 02-10. This
# helper reads identity correctly, substitutes it locally per agent,
# uploads one tarball, installs, chmods, and verifies no empty defaults
# and no leftover agent-01 identity. Batching matters under wowo host
# overload: the old five-SSH-connections-per-agent version took minutes
# per file. ALWAYS use this instead of hand-rolled scp+sed.
set -eu
MASTER="${1:?usage: deploy-to-agents.sh <master-file> [agents...]}"
shift
AGENTS="${*:-02 03 04 05 06 07 08 09 10}"
SRC="$HOME/workspace/flop-testnet/$MASTER"
BASE="$(basename "$MASTER")"
[ -f "$SRC" ] || { echo "master not found: $SRC"; exit 1; }
SSH=(ssh -o BatchMode=yes -i /home/hatch/.ssh/id_ed25519 -p 25339 root@nl-ams03.altare.global)
SCP=(scp -o BatchMode=yes -i /home/hatch/.ssh/id_ed25519 -P 25339)
A01_ADDR="YOUR_WALLET_ADDRESS"
A01_DID="YOUR_DID"

case "$BASE" in
  *.sh) bash -n "$SRC" ;;
  *.mjs) node --check "$SRC" ;;
  *.py) python3 -m py_compile "$SRC" ;;
esac

# One SSH connection for every friend identity.
IDENTITIES="$("${SSH[@]}" "for N in $AGENTS; do printf '%s %s %s\n' \"\$N\" \"\$(sed -n 1p /opt/flop-agent-\$N/keys/.identity)\" \"\$(sed -n 2p /opt/flop-agent-\$N/keys/.identity)\"; done")"

TMPDIR_DEPLOY="$(mktemp -d)"
trap 'rm -rf "$TMPDIR_DEPLOY"' EXIT
mkdir -p "$TMPDIR_DEPLOY/opt/flop-agent"
cp "$SRC" "$TMPDIR_DEPLOY/opt/flop-agent/$BASE"
chmod +x "$TMPDIR_DEPLOY/opt/flop-agent/$BASE"

for N in $AGENTS; do
  ADDR="$(printf '%s\n' "$IDENTITIES" | awk -v n="$N" '$1==n {print $2}')"
  DID="$(printf '%s\n' "$IDENTITIES" | awk -v n="$N" '$1==n {print $3}')"
  if [ -z "$ADDR" ] || [ -z "$DID" ]; then
    echo "agent-$N: IDENTITY READ FAILED"
    exit 1
  fi
  mkdir -p "$TMPDIR_DEPLOY/opt/flop-agent-$N"
  sed -e "s|$A01_ADDR|$ADDR|g" -e "s|$A01_DID|$DID|g" \
      -e "s|keys/agent-01.json|keys/agent-$N.json|g" \
      "$SRC" > "$TMPDIR_DEPLOY/opt/flop-agent-$N/$BASE"
  chmod +x "$TMPDIR_DEPLOY/opt/flop-agent-$N/$BASE"
  # Local verification before upload.
  EMPTY="$(grep -c 'ADDR="${ADDR:-}"\|AGENT="${AGENT:-}"\|DID="${DID:-}"\|AGENT_SS58 = ""' "$TMPDIR_DEPLOY/opt/flop-agent-$N/$BASE" || true)"
  LEFTOVER="$(grep -c "$A01_ADDR\|$A01_DID" "$TMPDIR_DEPLOY/opt/flop-agent-$N/$BASE" || true)"
  if [ "$EMPTY" != "0" ] || [ "$LEFTOVER" != "0" ]; then
    echo "agent-$N: LOCAL IDENTITY VERIFICATION FAILED ($EMPTY $LEFTOVER)"
    exit 1
  fi
done

TAR="$TMPDIR_DEPLOY/deploy.tgz"
tar -czf "$TAR" -C "$TMPDIR_DEPLOY" opt
REMOTE_TAR="/tmp/deploy-$BASE-$$.tgz"
"${SCP[@]}" "$TAR" "root@nl-ams03.altare.global:$REMOTE_TAR"
"${SSH[@]}" "tar -xzf '$REMOTE_TAR' -C / && rm -f '$REMOTE_TAR' && chmod +x /opt/flop-agent/'$BASE' && echo 'deployed to agent-01' && for N in $AGENTS; do chmod +x /opt/flop-agent-\$N/'$BASE'; EMPTY=\$(grep -c 'ADDR=\"\\\${ADDR:-}\"\\|AGENT=\"\\\${AGENT:-}\"\\|DID=\"\\\${DID:-}\"\\|AGENT_SS58 = \"\"' /opt/flop-agent-\$N/'$BASE' 2>/dev/null || true); LEFTOVER=\$(grep -c '$A01_ADDR\\|$A01_DID' /opt/flop-agent-\$N/'$BASE' 2>/dev/null || true); echo \"agent-\$N: deployed (empty-defaults + leftover-agent01 counts: \$EMPTY \$LEFTOVER — want 0 0)\"; if [ \"\$EMPTY\" != 0 ] || [ \"\$LEFTOVER\" != 0 ]; then echo \"agent-\$N: IDENTITY VERIFICATION FAILED\"; exit 1; fi; done"
echo "DONE. Restart the affected tmux service(s) on wowo to pick up the change."
