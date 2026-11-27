# Discord module ownership

The root executable starts the native client and serves MCP over stdio.
`discord-mcp-server` depends on `discord-client`. Both native and hosted
readers use the portable inbox code. Feature modules keep the existing public
paths through re-exports or inherent methods on the same type.

**Extension rule** — new feature family = new file in its family dir.

| Lane | Paths | Responsibility |
| --- | --- | --- |
| d1-modules | This map and the initial splits below | Structural boundaries and re-exports |
| d2-worker-test | `cloudflare/emulation/journeys/` | Hosted fixture journeys |
| d3a-messages | `crates/discord-client/src/model/` | Discord object projections and message content |
| d3b-rest | `crates/discord-client/src/api/` | Native REST operations and inbox API bindings |
| d4-cfnet | `cloudflare/src/discord.rs`, network emulation | Worker transport and network fixtures |
| d5-gateway | `gateway/`, `session/`, `credentials.rs`, client wiring and root CLI | Connection lifecycle and account state |
| d6-inbox | `crates/discord-client/src/inbox/`, Worker inbox, cache and unread adapters | Dispatch, persistence, access checks and reads |
| d7-capability | `docs/target/requirements/`, `docs/target/CAPABILITIES.md`, client fixtures | Credential evidence and parity register |
| d8-mcp | `crates/discord-mcp-server/src/`, Worker protocol and tool handlers | Tool contracts, schemas, annotations and routing |

## Discord client

Paths below are relative to `crates/discord-client/src/`.

| Directory | Files and responsibility |
| --- | --- |
| `model/` | `message.rs` owns messages, replies, forwards and search results. `attachment.rs`, `embed.rs`, `reaction.rs` and `sticker.rs` project nested content. `user.rs` and `guild.rs` own their objects. `channel.rs` includes DMs, threads and sidebar order. Add component and poll models here when those fields are implemented. |
| `api/rest/` | `mod.rs` owns `Query` and authenticated calls. `messages.rs` includes history, pins, mentions, uploads and message writes. `channels.rs` includes DMs and threads. `guilds.rs`, `users.rs` and `search.rs` own their endpoints. |
| `inbox/reduce/` | `mod.rs` maps event names to handlers on `State`. `ready.rs` builds the baseline. `message.rs`, `reaction.rs`, `channel.rs`, `thread.rs`, `guild.rs`, `member.rs` and `relationship.rs` own family handlers. `read_state.rs` projects unread rows and applies incoming read markers. `settings.rs` parses notification settings and resolves mutes. |
| `inbox/store/` | `mod.rs` owns account binding and transactions. `schema.rs` contains DDL and `migrate.rs` orders schema versions. `apply.rs` dispatches persisted operations. `messages.rs` owns message bodies, history, coverage and search. `read_state.rs` owns scopes, visibility, read markers and mentions. |
| `inbox/store/` | `checkpoint.rs` owns session and revision counters and page fences. `jobs.rs` selects preload targets. `cursors.rs` persists continuations. `replies.rs` journals outgoing reply attempts. |
| `inbox/read/` | `mod.rs` defines the host interface and shared cursor and authorization helpers. `inbox.rs` orders and hydrates inbox rows. `history.rs` reads cached or upstream pages. `search.rs` selects hits and context. `mentions.rs` preloads recent mentions and history. |

## MCP server

Under `crates/discord-mcp-server/src/tools/`, `auth.rs`, `read.rs`,
`write.rs` and `inbox.rs` each define an rmcp router with its own annotated
handlers. `mod.rs` combines the four routers and applies the inbox feature
switches. `params.rs` defines native request and response wrappers.
`contract.rs` defines the inbox schemas shared with the Worker.
