#!/usr/bin/env bash
# ICN Devnet Node Entrypoint
# Initializes identity + config on first run, then starts the daemon.
set -euo pipefail

DATA_DIR="${ICN_DATA_DIR:-/data/node}"
# icn.toml is the canonical name `icnd --init` writes and `--config` reads
# (icn#2755). Defined once here; every reference below follows it.
CONFIG_FILE="$DATA_DIR/icn.toml"
GATEWAY_PORT="${ICN_GATEWAY_PORT:-8000}"
P2P_PORT="${ICN_P2P_PORT:-9000}"
BOOTSTRAP_PEERS="${ICN_BOOTSTRAP_PEERS:-}"
NODE_NAME="${ICN_NODE_NAME:-node}"
KEYSTORE_PASSPHRASE="${ICN_KEYSTORE_PASSPHRASE:-devnet-insecure}"
GENESIS_FILE="${ICN_GENESIS_FILE:-}"

# Determine network_id: read from shared genesis file if present, else fall back to NODE_NAME
NETWORK_ID="$NODE_NAME"
if [ -n "$GENESIS_FILE" ] && [ -f "$GENESIS_FILE" ]; then
  _gid=$(python3 -c "import json; d=json.load(open('$GENESIS_FILE')); print(d.get('network_id',''))" 2>/dev/null || echo "")
  if [ -n "$_gid" ]; then
    NETWORK_ID="$_gid"
  fi
  echo "[$NODE_NAME] Genesis file: $GENESIS_FILE (network_id=$NETWORK_ID)"
fi

# Create data dir
mkdir -p "$DATA_DIR"

# Initialize identity + config if not already done
if [ ! -f "$CONFIG_FILE" ]; then
  echo "[$NODE_NAME] First run — initializing identity and config..."
  echo "$KEYSTORE_PASSPHRASE" | icnd --init --data-dir "$DATA_DIR" --node-name "$NETWORK_ID"
  echo "[$NODE_NAME] Identity initialized."
fi

# Override config for devnet: enable gateway, set ports.
# The in-container gateway binds 0.0.0.0 because Docker can only publish a
# non-loopback listener (docker-compose.yml publishes it on the host's 127.0.0.1).
# Consequence: the dev standing bootstrap (POST /v1/commons/dev/bootstrap-standing)
# is mounted only on a loopback bind, so it is never available on this devnet, and
# the compose file deliberately sets no dev-bootstrap gate env.
# Patch in-place if [gateway] section already exists (icnd --init writes one);
# append a new section only if it's absent.
if grep -q '^\[gateway\]' "$CONFIG_FILE" 2>/dev/null; then
  # Section already there — patch enabled and bind_addr within that section.
  # sed range: from [gateway] up to (not including) the next section header or EOF.
  sed -i "/^\[gateway\]/,/^\[/{
    s|^enabled *=.*|enabled = true|
    s|^bind_addr *=.*|bind_addr = \"0.0.0.0:${GATEWAY_PORT}\"|
  }" "$CONFIG_FILE"
  # If bind_addr was absent in the section, append it after the [gateway] line.
  if ! grep -A20 '^\[gateway\]' "$CONFIG_FILE" | grep -q '^bind_addr'; then
    sed -i "/^\[gateway\]/a bind_addr = \"0.0.0.0:${GATEWAY_PORT}\"" "$CONFIG_FILE"
  fi
else
  printf '\n[gateway]\nenabled = true\nbind_addr = "0.0.0.0:%s"\n' "$GATEWAY_PORT" >> "$CONFIG_FILE"
fi

# Metrics: `icnd --init` writes metrics_bind_addr = "127.0.0.1" (loopback only), which Docker
# cannot publish and Prometheus on the devnet network cannot scrape. Rebind it to the
# dual-stack wildcard (exactly the pre-existing bind); compose publishes it on the host's
# 127.0.0.1 only. Replace the key if present, else add it under [observability]. A second
# `metrics_bind_addr` line would be a TOML duplicate-key error.
if grep -q '^metrics_bind_addr' "$CONFIG_FILE" 2>/dev/null; then
  sed -i 's|^metrics_bind_addr *=.*|metrics_bind_addr = "::"|' "$CONFIG_FILE"
elif grep -q '^\[observability\]' "$CONFIG_FILE" 2>/dev/null; then
  sed -i '/^\[observability\]/a metrics_bind_addr = "::"' "$CONFIG_FILE"
else
  printf '\n[observability]\nmetrics_bind_addr = "::"\n' >> "$CONFIG_FILE"
fi

# Gateway JWT secret. `icnd --init` provisions an OS-random, 0600 secret in the config, and an
# operator-supplied ICN_GATEWAY_JWT_SECRET always wins. There is no shared constant. A data
# volume created by an older image can still hold an empty or legacy DID-derived secret
# (`icn-dev-...`); in that case give this start a fresh random secret through the environment
# (it takes precedence over the file) instead of serving a predictable key. The value is never
# printed.
if [ -z "${ICN_GATEWAY_JWT_SECRET:-}" ]; then
  if ! grep -Eq '^jwt_secret *= *"[^"]{32,}"' "$CONFIG_FILE" 2>/dev/null \
     || grep -Eq '^jwt_secret *= *"icn-dev-' "$CONFIG_FILE" 2>/dev/null; then
    ICN_GATEWAY_JWT_SECRET="$(od -An -N32 -tx1 /dev/urandom | tr -d ' \n')"
    export ICN_GATEWAY_JWT_SECRET
    echo "[$NODE_NAME] Gateway JWT secret: per-start random (config holds none or a legacy value)"
  fi
fi

# Configure bootstrap peers
if [ -n "$BOOTSTRAP_PEERS" ]; then
  echo "[$NODE_NAME] Bootstrap peers: $BOOTSTRAP_PEERS"
fi

# Build bootstrap peer args
BOOTSTRAP_ARGS=""
IFS=',' read -ra PEERS <<< "$BOOTSTRAP_PEERS"
for peer in "${PEERS[@]}"; do
  if [ -n "$peer" ]; then
    BOOTSTRAP_ARGS="$BOOTSTRAP_ARGS --bootstrap-peer $peer"
  fi
done

echo "[$NODE_NAME] Starting ICN daemon..."
echo "  Data dir: $DATA_DIR"
echo "  Gateway:  0.0.0.0:$GATEWAY_PORT"
echo "  P2P:      0.0.0.0:$P2P_PORT"

# Start daemon with gateway enabled
# shellcheck disable=SC2086
exec icnd \
  --config "$CONFIG_FILE" \
  --gateway-enable \
  $BOOTSTRAP_ARGS
