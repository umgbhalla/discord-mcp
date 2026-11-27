# Discord MCP reader for Cloudflare Workers

This separate Rust/Wasm package exposes an authenticated HTTP MCP endpoint at
`POST /mcp`. It reads the account identity, guilds, channels, DMs, messages, search results, pins,
mentions, threads, unread state and user lookup results for one configured
Discord account. Use the tool parameters from `tools/list` for pagination and
filters. For an individual message, use `discord_get_message` with its channel and message IDs to retrieve the full Discord message object. Results reflect the access Discord grants the configured credential.

This README describes the current Worker. The [target runtime design](../docs/target/RUNTIME.md)
covers the next storage, sync, latency, and networking changes.

## Build locally

From this directory:

```sh
rustup target add wasm32-unknown-unknown
cargo install worker-build --version 0.9.0 --locked
worker-build --release --locked
```

The build writes the Worker entry point to `build/index.js`. Runtime bindings
are declared in `wrangler.toml`. The build needs no account credentials.

## Runtime configuration

Supply two Worker secrets. `DISCORD_TOKEN` holds the account credential used for
outbound reads. `MCP_ACCESS_TOKEN` is a separate high-entropy secret for MCP
clients. Clients send the latter as `Authorization: Bearer <MCP_ACCESS_TOKEN>`.
Keep both secrets outside the repository. Use a client supporting MCP over HTTP.

The Worker sends reads to an SQLite-backed Durable Object selected by a digest
of the Discord credential. It caches successful small results for reuse for
15 seconds and keeps up to 256 entries. Expiration controls reuse; cached
content can remain in storage until cleanup on a later write. Rotating the
Discord credential selects a different object. A cache miss uses Discord HTTPS,
or a short-lived outbound Gateway WebSocket for unread state. No account writes
or message acknowledgements are exposed. Discord rate limits and gateway
availability apply. The cache is for repeated queries, not a full account archive.

## Inbox (opt-in)

Set the `INBOX_ENABLED` var to `true` and `DISCORD_ACCOUNT_ID` to the user ID
of the account `DISCORD_TOKEN` belongs to. `tools/list` then also lists
`discord_inbox`, `discord_inbox_history` and `discord_inbox_search`, with the
same schemas and read semantics as the native server: the Worker depends on
the `discord-client` and `discord-mcp-server` crates without their `native`
feature and runs their reducer, store and read operations. The native-only
`discord_inbox_reply` is never listed, and calling it returns an unknown-tool
error.

Inbox calls go to the `AccountInbox` Durable Object named after
`INSTALLATION_ID` (default `default`) and `DISCORD_ACCOUNT_ID`, never after the
token. On its first request the object opens a gateway session and keeps it
open until no request has arrived for 10 minutes. Until that session's READY
confirms the configured account and current channel access, reads return
`syncing` with no rows. If READY names a different account, the object opens no
store and keeps returning that error. Every gateway dispatch and fetched page
commits in one `storage.transactionSync` call, so a failed statement rolls back
the whole dispatch. The object never sends, edits or acknowledges anything.

The class has its own `v2` migration and binding (`ACCOUNT_INBOX`). The
`AccountReads` cache and its `v1` migration are unchanged.

For local emulation only, `DISCORD_API_ORIGIN` and `DISCORD_GATEWAY_URL` point
the object at a fixture server instead of Discord. `INBOX_TEST_REJECT_MESSAGE_ID`
makes storing that message ID fail, so you can observe the rollback. Leave all
three unset in deployments.

## Protocol versions

Clients that `initialize` with 2025-11-25 or 2025-06-18 keep the existing
behavior. A request carrying `io.modelcontextprotocol/protocolVersion`
2026-07-28 in `params._meta` is served statelessly. Its
`MCP-Protocol-Version` and `Mcp-Method` headers, and `Mcp-Name` for
`tools/call` (plain or `=?base64?...?=`), must match the body. A mismatch
returns 400 with `-32020`. An unsupported version returns 400 with `-32022`
and the supported versions. An unknown method returns 404, and GET returns 405.
`server/discover` lists the supported versions.

## Local emulation

`emulation/run.sh <phase>` runs this Worker under local Wrangler against a
fixture Discord (`emulation/discord.ts`, needs Bun) and prints a transcript.
No real account is used. The phases are:

- `journey`: inbox, history, search and cursors.
- `restart`: state persisted across a runtime restart.
- `rollback`: an injected mid-dispatch fault.
- `eviction`: the recovery alarm after a restart with no requests.
- `modern`: 2026-07-28 header validation and errors.
