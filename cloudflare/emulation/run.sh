#!/bin/bash
# Runs the Worker under local Wrangler against the fixture Discord in
# discord.ts and prints one transcript. No real Discord account is used.
#   emulation/run.sh journey|restart|rollback|modern|eviction|network
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
phase=${1:-journey}
case "$phase" in
  network) exec "$here/network/run.sh" ;;
  journey|restart|rollback|modern|eviction) ;;
  *) echo "Usage: $0 journey|restart|rollback|modern|eviction|network" >&2; exit 2 ;;
esac
state=${STATE:-$here/.state}
read -r -a wrangler <<< "${WRANGLER:-npx --yes wrangler@4.168.0}"
export WRANGLER_SEND_METRICS=false
export CLOUDFLARE_LOAD_DEV_VARS_FROM_DOT_ENV=false
vars=(--var INBOX_ENABLED:true --var DISCORD_ACCOUNT_ID:1 --var DISCORD_TOKEN:fixture-token
      --var MCP_ACCESS_TOKEN:test-mcp-token --var DISCORD_NETWORK_ROUTE:fixture
      --var DISCORD_API_ORIGIN:http://127.0.0.1:8790/api/v9
      --var DISCORD_GATEWAY_URL:ws://127.0.0.1:8790/gateway)
[ "$phase" = rollback ] && vars+=(--var INBOX_TEST_REJECT_MESSAGE_ID:950)
fixture_pid=
worker_pid=

launch() {
  exec python3 -c 'import os, sys; os.setsid(); os.execvp(sys.argv[1], sys.argv[1:])' "$@"
}

stop_group() {
  local pid=$1
  if [ -n "$pid" ]; then
    kill -TERM -- "-$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
  fi
}

trap 'stop_group "$worker_pid"; stop_group "$fixture_pid"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

wait_ready() {
  local pid=$1 log=$2 message=$3 attempts=$4
  for (( attempt=0; attempt<attempts; attempt++ )); do
    kill -0 "$pid" 2>/dev/null || break
    if grep -qF "$message" "$log"; then return 0; fi
    sleep 1
  done
  tail -35 "$log" >&2
  return 1
}

start() {
  (cd "$here/.." && launch "${wrangler[@]}" dev --local --ip 127.0.0.1 --port 8787 \
    --inspector-port 0 --persist-to "$state" "${vars[@]}" --show-interactive-dev-session=false) \
    > "$state.log" 2>&1 &
  worker_pid=$!
  wait_ready "$worker_pid" "$state.log" "Ready on" 300
}

mkdir -p "$state"
state=$(cd "$state" && pwd)
(cd "$here" && launch env FIXTURE_PORT=8790 FIXTURE_RESET_PORT= bun discord.ts) \
  > "$state.fixture.log" 2>&1 &
fixture_pid=$!
wait_ready "$fixture_pid" "$state.fixture.log" "fixture listening on 8790" 15
start
case "$phase" in
  modern) (cd "$here" && bun modern.ts) ;;
  eviction)
    (cd "$here" && bun drive.ts touch)
    stop_group "$worker_pid"
    worker_pid=
    start
    echo "runtime restarted; waiting for the recovery alarm"; sleep 75
    curl -s localhost:8790/control/requests ;;
  *) (cd "$here" && bun drive.ts "$phase") ;;
esac
