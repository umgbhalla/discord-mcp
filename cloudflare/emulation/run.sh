#!/bin/bash
# Runs the Worker under local Wrangler against the fixture Discord in
# discord.ts and prints one transcript. No real Discord account is used.
#   emulation/run.sh journey|restart|rollback|modern|eviction|network
set -u
here=$(cd "$(dirname "$0")" && pwd)
state=${STATE:-$here/.state}
wrangler=${WRANGLER:-npx --yes wrangler@4.168.0}
phase=${1:-journey}
[ "$phase" = network ] && exec "$here/network/run.sh"
vars=(--var INBOX_ENABLED:true --var DISCORD_ACCOUNT_ID:1 --var DISCORD_TOKEN:fixture-token
      --var MCP_ACCESS_TOKEN:test-mcp-token --var DISCORD_NETWORK_ROUTE:fixture
      --var DISCORD_API_ORIGIN:http://127.0.0.1:8790/api/v9
      --var DISCORD_GATEWAY_URL:ws://127.0.0.1:8790/gateway)
[ "$phase" = rollback ] && vars+=(--var INBOX_TEST_REJECT_MESSAGE_ID:950)
start() {
  (cd "$here/.." && $wrangler dev --local --ip 127.0.0.1 --port 8787 --persist-to "$state" \
    "${vars[@]}" --show-interactive-dev-session=false > "$state.log" 2>&1 &)
  until grep -qE "Ready on|ERROR" "$state.log" 2>/dev/null; do sleep 1; done
}
stop() { pkill -f "wrangler dev --local --ip 127.0.0.1 --port 8787"; pkill -f workerd; sleep 2; }
mkdir -p "$state"
(cd "$here" && bun discord.ts > "$state.fixture.log" 2>&1 &)
sleep 1
start
case "$phase" in
  modern) (cd "$here" && bun modern.ts) ;;
  eviction)
    (cd "$here" && bun drive.ts touch)
    stop; start
    echo "runtime restarted; waiting for the recovery alarm"; sleep 75
    curl -s localhost:8790/control/requests ;;
  *) (cd "$here" && bun drive.ts "$phase") ;;
esac
stop
pkill -f "bun discord.ts"
