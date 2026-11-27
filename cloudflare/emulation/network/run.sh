#!/bin/bash
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
cloudflare=$(cd "$here/../.." && pwd)
scratch=$(mktemp -d "${TMPDIR:-/tmp}/discord-network.XXXXXX")
fixture_pid=
worker_pid=
trap 'exit 130' INT
trap 'exit 143' TERM

stop_group() {
  local pid=$1
  if [ -n "$pid" ]; then
    kill -TERM -- "-$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
  fi
}

# The EXIT trap calls this function.
# shellcheck disable=SC2329
cleanup() {
  local status=$1
  stop_group "$worker_pid"
  stop_group "$fixture_pid"
  if [ "$status" -ne 0 ]; then
    for log in "$scratch"/*.log; do
      [ -f "$log" ] && tail -35 "$log" >&2
    done
  fi
  rm -rf "$scratch"
}
trap 'cleanup "$?"' EXIT

# Independent ports and process groups let other lanes run Wrangler during this test.
read -r worker_port fixture_port reset_port < <(python3 - <<'PY'
import socket
with socket.socket() as worker, socket.socket() as fixture, socket.socket() as reset:
    for sock in (worker, fixture, reset):
        sock.bind(("127.0.0.1", 0))
    print(*(sock.getsockname()[1] for sock in (worker, fixture, reset)))
PY
)
launch() {
  exec python3 -c 'import os, sys; os.setsid(); os.execvp(sys.argv[1], sys.argv[1:])' "$@"
}
wait_ready() {
  local url=$1 pid=$2
  for (( attempt=0; attempt<120; attempt++ )); do
    kill -0 "$pid" 2>/dev/null || return 1
    if curl -s --max-time 1 -o /dev/null "$url"; then return 0; fi
    sleep 0.25
  done
  return 1
}

# Build the production modules plus a test-only DO for observing outbound close frames.
mkdir -p "$scratch/cloudflare/src"
for entry in Cargo.toml crates src README.md; do
  ln -s "$cloudflare/../$entry" "$scratch/$entry"
done
cp "$cloudflare/Cargo.toml" "$cloudflare/Cargo.lock" "$scratch/cloudflare/"
for path in "$cloudflare"/src/*; do
  if [ "$(basename "$path")" = lib.rs ]; then
    cp "$path" "$scratch/cloudflare/src/"
  else
    ln -s "$path" "$scratch/cloudflare/src/"
  fi
done
cp "$here/probe.rs" "$scratch/cloudflare/src/network_probe.rs"
printf '\nmod network_probe;\n' >> "$scratch/cloudflare/src/lib.rs"
cp "$here/index.js" "$scratch/cloudflare/"
cp "$here/proxy.js" "$scratch/"
(
  cd "$scratch/cloudflare"
  CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$cloudflare/target}" worker-build --release --locked --no-opt
) > "$scratch/build.log" 2>&1 || { echo "FAIL network probe build"; exit 1; }

# The production config supplies the two production DOs and their migrations.
# Remove the custom build hook because the emulation artifact is already built.
sed -e '/^\[build\]/d' -e '/^command = /d' -e 's|^main = .*|main = "index.js"|' \
  "$cloudflare/wrangler.toml" > "$scratch/cloudflare/wrangler.toml"
cat >> "$scratch/cloudflare/wrangler.toml" <<'TOML'

[[durable_objects.bindings]]
name = "NETWORK_PROBE"
class_name = "NetworkProbe"

[[migrations]]
tag = "network-emulation"
new_sqlite_classes = ["NetworkProbe"]
TOML
cp "$scratch/cloudflare/wrangler.toml" "$scratch/cloudflare/binding.toml"
cat >> "$scratch/cloudflare/binding.toml" <<'TOML'

[[services]]
binding = "DISCORD_EGRESS"
service = "network-fixture-proxy"
TOML
cat > "$scratch/proxy.toml" <<TOML
name = "network-fixture-proxy"
main = "proxy.js"
compatibility_date = "2026-11-26"
[vars]
FIXTURE_PORT = "$fixture_port"
FIXTURE_RESET_PORT = "$reset_port"
TOML

export FIXTURE_PORT="$fixture_port" FIXTURE_RESET_PORT="$reset_port"
launch bun "$here/../discord.ts" > "$scratch/fake-discord.log" 2>&1 &
fixture_pid=$!
fixture="http://127.0.0.1:$fixture_port"
origin="http://127.0.0.1:$worker_port"
wait_ready "$fixture/control/requests" "$fixture_pid" || { echo "FAIL fixture startup"; exit 1; }

read -r -a wrangler <<< "${WRANGLER:-npx --yes wrangler@4.168.0}"
export WRANGLER_SEND_METRICS=false
export CLOUDFLARE_LOAD_DEV_VARS_FROM_DOT_ENV=false
cd "$scratch"

fail=0
for mode in fixture binding invalid missing fixture-unselected; do
  route=$mode
  configs=(--config "$scratch/cloudflare/wrangler.toml")
  endpoints=()
  case "$mode" in
    binding) configs=(--config "$scratch/cloudflare/binding.toml" --config "$scratch/proxy.toml") ;;
    missing) route=binding ;;
    fixture-unselected) route=public ;;
  esac
  if [ "$mode" = fixture ] || [ "$mode" = fixture-unselected ]; then
    endpoints=(--var DISCORD_API_ORIGIN:"$fixture/api/v9" --var DISCORD_GATEWAY_URL:"ws://127.0.0.1:$fixture_port/gateway")
  fi
  launch "${wrangler[@]}" dev --local "${configs[@]}" --ip 127.0.0.1 --port "$worker_port" \
    --inspector-port 0 --persist-to "$scratch/state-$mode" --show-interactive-dev-session=false \
    --var INBOX_ENABLED:false --var DISCORD_NETWORK_ROUTE:"$route" \
    "${endpoints[@]+"${endpoints[@]}"}" \
    --var DISCORD_TOKEN:fixture-token --var MCP_ACCESS_TOKEN:test-mcp-token > "$scratch/$mode.log" 2>&1 &
  worker_pid=$!
  if wait_ready "$origin/" "$worker_pid"; then
    bun "$here/drive.ts" "$mode" "$origin" "$fixture" || fail=1
  else
    echo "FAIL $mode: Worker startup"
    fail=1
  fi
  stop_group "$worker_pid"
  worker_pid=
done
exit "$fail"
