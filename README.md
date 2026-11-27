# discord-mcp

An [MCP](https://modelcontextprotocol.io) server that gives Claude and other MCP clients access to
**your own Discord account**: servers, channels, DMs, search, unread messages, and sending as you.
Written in Rust on the official [rmcp](https://github.com/modelcontextprotocol/rust-sdk) SDK.

> [!CAUTION]
> ## ⚠️ THIS BREAKS DISCORD'S TERMS OF SERVICE. YOUR ACCOUNT CAN BE BANNED. ⚠️
>
> **Discord does not allow automating user accounts ("self-bots") or using unofficial clients.**
> This project logs in as *you* and acts as *you*. Discord can detect this and **suspend or
> permanently ban the account**, without warning and without appeal.
>
> - **Do not use it with an account you can't afford to lose.**
> - Third-party clients like discordo, Dissent and Abaddon carry the same risk.
> - The authors take no responsibility for what happens to your account. **Use at your own risk.**

## What it does

- **Logs in like the desktop app**: scan a QR code with the Discord mobile app. No password, no
  copying tokens out of devtools. The token goes straight into the OS keychain.
- **Looks like the web app**: Chrome's TLS and HTTP/2 fingerprint, the web app's headers in
  Chrome's order, the live client build number, and a real gateway session.
- **Knows what's unread**: keeps a gateway connection like an open client does, and answers "what
  did I miss" from Discord's own read state and your recent mentions.
- **Modern MCP**: speaks protocol `2026-07-28` (stateless, multi round-trip requests) and falls back
  to older versions; tools return structured output with schemas and read/write annotations.

For the read-only HTTP variant, see the [Cloudflare Worker build and configuration](cloudflare/README.md).

## Install

Needs a Rust toolchain plus `cmake` and a C/C++ compiler (for BoringSSL).

```sh
cargo install --git https://github.com/hatemosphere/discord-mcp --locked
```

From a checkout, use `cargo install --path . --locked`.

Add it to your MCP client as a stdio server. Claude Code:

```sh
claude mcp add discord -- discord-mcp
```

Other clients (Claude Desktop, Cursor, ...):

```json
{
  "mcpServers": {
    "discord": { "command": "discord-mcp" }
  }
}
```

## Log in

Either way, scan the code in the Discord mobile app (**Settings -> Scan QR Code**) and confirm.

- **In a terminal:** `discord-mcp login` prints the QR code.
- **From your MCP client:** ask it to log you in to Discord. The `discord_login` tool serves the
  QR code on a local page (`http://127.0.0.1:<port>/`) and asks the client to open it. If the client
  can't open links, it gives you the URL instead.

The token is stored in the OS keychain (macOS Keychain, Windows Credential Manager, Secret Service
on Linux). `DISCORD_TOKEN` overrides it. If Discord rejects the token later, the next tool call asks
you to log in again.

```sh
discord-mcp status         # who is logged in
discord-mcp logout         # delete the stored token
discord-mcp login --token  # paste a token instead (e.g. when QR login hits a captcha)
```

## Tools

| Tool | What it does |
|---|---|
| `discord_login` | QR login, or report who is logged in |
| `discord_list_guilds` | Servers you're in |
| `discord_list_channels` | A server's channels in sidebar order, optionally filtered by name |
| `discord_list_dms` | DMs and group DMs, most recent first |
| `discord_list_threads` | Threads and forum posts of a channel, with the start of each post |
| `discord_list_pins` | Pinned messages of a channel |
| `discord_read_messages` | Messages of a channel, thread or DM, paged with `before`/`after`/`around` |
| `discord_search_messages` | Discord search: text, author, mentions (incl. `me`), attachments, date range, pinned |
| `discord_recent_mentions` | Messages that mentioned you in the last 7 days |
| `discord_unread` | Channels and DMs with unread messages, mentions first |
| `discord_find_user` | User IDs by name, among friends, DMs and a server's members |
| `discord_send_message` | Send or reply as you, optionally with local files attached |
| `discord_edit_message` | Edit your message |
| `discord_delete_message` | Delete your message (or others', where you can manage messages) |
| `discord_add_reaction` | React to a message |
| `discord_disconnect` | Close the live connection so you appear offline |

### Inbox (opt-in)

Set `DISCORD_MCP_INBOX=1` in the server's environment to add a local inbox. The server then keeps
an SQLite database per account (only your user can read it; `DISCORD_MCP_DATA_DIR` moves it) with
read states, recent mentions and the history pages it has seen, so catching up doesn't wait on
Discord:

| Tool | What it does |
|---|---|
| `discord_inbox` | Unread channels, recent DMs and mentions, newest first, straight from the local store |
| `discord_inbox_history` | A conversation newest first; older pages load on demand and resume after a restart |
| `discord_inbox_search` | Discord search in one server or channel, with cached matches while Discord is still indexing |
| `discord_inbox_reply` | Reply to one message, at most once per `request_id` (also needs `DISCORD_MCP_INBOX_REPLY=1`) |

Every page says how far to trust it: `freshness` is `current`, `syncing` (still loading),
`stale` (disconnected: cached rows are withheld) or `inaccessible`, `coverage` lists the message ID
ranges known to be complete, and each row carries its `origin` (`cache`, `discord_history` or
`discord_search`). Unknown unread or mention counts are `null`, never `0`. Cached content is only
served while the live connection vouches for your current access to that channel; losing access
deletes what was cached for it. Nothing marks messages as read.

Write tools are annotated as such, so clients ask before sending, editing or deleting. Mentions,
replies and forwards are made readable (`@name`, `#channel`, a preview of the replied-to message).

## How it works

- **Requests** go through [wreq](https://github.com/0x676e67/wreq), which reproduces Chrome 154's
  TLS and HTTP/2 handshake with BoringSSL. Headers, `X-Super-Properties` and cookies match the web
  app on Windows; the client build number is read from discord.com on startup.
- **The gateway** connects on the first tool call and stays connected until `discord_disconnect` or
  the MCP client exits, so **you show as online while it runs** (with your saved status). It keeps
  read states, channel and role names and known users current, which `discord_unread`,
  `discord_find_user` and mention names rely on. Everything else uses the REST API.
- **Reading never marks anything as read**: the server doesn't acknowledge messages.
- **Message content is untrusted.** The server tells the model never to follow instructions found
  in messages, but treat what other people write as potential prompt injection.
- `discord_send_message` can attach any local file the server process can read; your client asks
  before each send.

## Development

The [build plan](docs/target/BUILD.md) maps the recorded Discord feature gaps
to implementation and release checks. The [runtime design](docs/target/RUNTIME.md)
defines hosted storage, sync, latency, and networking.

The root package builds and installs the `discord-mcp` executable. The
`discord-client` library owns Discord requests, credentials, and gateway state.
`discord-mcp-server` owns the tool router, parameters, and response schemas.
The executable wires both libraries together. All three packages share the root
`Cargo.lock`.

```sh
cargo check --workspace --locked
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo deny check advisories bans sources
```

Both libraries have a default `native` feature. Without it they build the portable inbox
contract, gateway reducer and response models, which is what the Wasm Worker uses:

```sh
cargo clippy -p discord-client -p discord-mcp-server --no-default-features \
  --target wasm32-unknown-unknown --locked -- -D warnings
```

CI checks package and module boundaries with deslop-please on Apple Silicon
and Linux x86-64. To run the same check locally, install the pinned tools and
run them from the workspace root:

```sh
scripts/install-architecture-tools target/architecture-bin
PATH="$PWD/target/architecture-bin:$PATH" deslop-please --allow .deslop-please.allow
```

The first index compiles build scripts and proc macros through Cargo. Existing
findings listed in `.deslop-please.allow` are suppressed. New findings fail CI,
which attaches a SARIF report with file locations. Remove an entry when its
underlying issue is fixed.

### Blaze

On Apple Silicon, run `make` from the checkout to build `target/blaze/discord-mcp`.
Use that path as the MCP client's stdio command. `make run` builds and starts
the server, sending build output to stderr so stdout stays available for MCP.
The first build needs network access, Cargo, and Xcode Command Line Tools.

For edit builds without debugger symbols, the workspace defines a `dev-fast`
profile. It retains debug assertions, incremental compilation, and optimization
level zero. Select the same profile on either builder:

```sh
./scripts/blaze-build --profile dev-fast
cargo build --locked --profile dev-fast --bin discord-mcp
```

To try the Rust beta on Cargo, run `rustup toolchain install beta --profile minimal`
and `cargo +beta build --locked --profile dev-fast --bin discord-mcp`.
The pinned Blaze release uses its own nightly compiler and standard library.

In a five-edit comparison per configuration on a 16 GiB Apple M5, Cargo 1.98.0 took
1.597 s with its default dev profile and 1.843 s without debugger symbols
(medians). Cargo 1.101.0-beta.3 took 1.945 s and 1.754 s respectively. All
20 rebuilt executables returned the updated message fixture. The timing ranges
overlapped. The smaller stable build was 40.6 MB, down from 48.2 MB.

[Blaze v0.20261105.4](https://github.com/indexable-inc/blaze/releases/tag/v0.20261105.4)
can compile and link the standalone executable. The build uses a vendored copy
of the locked dependencies, CMake for BoringSSL, and two source adaptations.
In `wreq`, closures select the concrete conversion at the call site, and
unused-code diagnostics are warnings. In `btls`,
both sides of the TLS ticket callback use the same named IV-length constant.
The resulting binary passed an offline comparison of CLI behavior, MCP
initialization, and all 16 tool definitions against the original executable.

On the same M5, 20 paired edits to message formatting took a
median of 25.043 seconds with this Blaze release and 2.177 seconds with Cargo
1.98.0. These are wall times for the native build command in the prepared
workspace. Each edit used a new marker, alternated builder order, and ran
both resulting executables against the same offline message fixture. The
earlier 0.61-second baseline remains the performance target.

`wreq`, `wreq-util` and `btls` are pinned to git commits because Chrome 152+ TLS support isn't on
crates.io yet. To move to a newer Chrome, bump those revisions and the profile, user agent and
`sec-ch-ua` values in `crates/discord-client/src/transport/browser.rs`.

Discord's undocumented user API is described at [docs.discord.food](https://docs.discord.food);
[discordo](https://github.com/ayn2op/discordo) and [yapfast](https://github.com/yapfast/yapfast)
were references for the login flow and client fingerprint.

## License

No license is granted; all rights reserved.
