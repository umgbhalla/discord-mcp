# Live end-to-end verification on Pantheon

Fixture runs answer whether the code does what the register says. A live run
answers whether Discord agrees. This target turns every row whose acceptance
needs Discord itself into a repeatable scenario on **Pantheon**, a Discord
server the project controls. A row with acceptance mode `live-required` in
[CAPABILITIES.md](CAPABILITIES.md) closes only with a passing scenario from
this harness. [Build plan](BUILD.md) · [Runtime design](RUNTIME.md) ·
[Requirements register](requirements/README.md)

> [!CAUTION]
> The client under test logs in as a user account. Discord can suspend or ban
> it. Use a dedicated test account, not an account you cannot lose.

## Actors

| Actor | Credential | Role |
|---|---|---|
| Client under test | Test **user** account token (`DISCORD_MCP_E2E_TOKEN`), a member of Pantheon only | Runs `discord-mcp` over stdio, and the Worker over HTTP for hosted runs. Every assertion is made from its view. |
| Counterpart | **Bot** application token (`DISCORD_MCP_E2E_BOT_TOKEN`), invited to Pantheon | Generates traffic through Discord's documented bot API: messages of each type, mentions, replies, edits, deletes, reactions, polls, embeds, components, threads, forum posts, pins, and role and permission changes. Bots are within Discord's terms of service. |
| Owner (optional) | The owner's own client, by hand | Scenarios that need a second human account, such as friend requests, message requests and group DMs. Never automated. |

Tokens live in the OS keychain or the environment of the run, never in the
repository. Evidence never contains tokens, real user IDs other than the test
actors, or message content other than the harness's own markers.

## Pantheon layout

The harness resolves the guild by name (`Pantheon`) once, then pins its ID in
the local, uncommitted config `~/.config/discord-mcp/e2e.toml`. Setup creates
these channels and roles if they are missing, through the counterpart bot:

| Channel or role | Purpose |
|---|---|
| `#e2e-text` | Message types, flags, mentions, replies, forwards, edits, deletes, reactions, polls, stickers |
| `#e2e-media` | Attachments of each kind, embeds, suppressed embeds, voice-message flag |
| `#e2e-forum` (forum, with tags) | Forum posts, tags, archived and active threads, thread search |
| `#e2e-threads` | Public and private threads, thread members, archive and unarchive |
| `#e2e-news` (announcement) | Crossposts and followed channels |
| `#e2e-restricted` + role `e2e-access` | Gaining and losing access: the bot grants and revokes the role, and cached content must follow |
| `#e2e-muted` | Mute and notification-setting rules for unread and mention counts |
| `#e2e-sandbox` | The only channel where the client under test may write (package 5 writes) |
| DM with the counterpart bot | DM unread, mentions and the bot-DM case behind V1 |

## Safety rules

1. **Allowlist.** The harness refuses any guild except Pantheon and any DM
   except the counterpart bot's. A request whose target falls outside the
   allowlist fails before it is sent.
2. **Passive by default.** The client under test never acknowledges messages
   (no `/ack`) and never changes settings. Writes are made only in
   `#e2e-sandbox` and only by package 5 scenarios.
3. **No identity-layer changes.** Runs use the shipped client as it is. The
   harness adds no telemetry, presence signals or human-like timing.
4. **Pacing.** Requests run one at a time. A 429 stops the scenario and records
   `retry_after`. A scenario does not retry automatically.
5. **Cleanup.** Each scenario deletes the bot's own messages and threads
   afterwards. A failed run leaves its markers for diagnosis, tagged with the
   run ID.

## Harness

A dev-only workspace package, `crates/discord-e2e` (`publish = false`, not a
dependency of the shipped crates), with a `discord-e2e` binary:

```sh
discord-e2e setup                  # resolve Pantheon, create channels and roles, pin IDs
discord-e2e run [--family M|R|G|N|T|W|V] [--row M12] [--hosted URL]
discord-e2e report                 # write evidence for the last run
```

Each scenario runs four steps:

1. Arrange: the bot creates the state.
2. Act: the client under test reads it through MCP tools, black box, the same
   calls a client makes.
3. Assert: compare the answer with what the bot created and with Discord's own
   answer to the same query through the bot's API.
4. Record evidence.

Gateway scenarios also assert on the client's view of the live dispatch, by
reading the inbox after the event.

The black-box rule matters: the harness talks to `discord-mcp` over stdio
(`target/blaze/discord-mcp`) and to the Worker over HTTP. It does not link the
client crate, so a pass shows what an MCP caller actually sees.

## Scenario families

| Family | Rows | Scenarios |
|---|---|---|
| Not verified live | V1–V4 | V1 incoming DM updates unread and mention counts. V2 search returns 202 while indexing, then results. V3 the hosted inbox on real Cloudflare against Pantheon. V4 Gateway connection parameters agree with Discord's observed behaviour. |
| Message data | M1–M326 | The bot posts each type, flag, attachment, embed, component, poll, sticker, forward and reply shape it can produce. The client reads it through history, pins, search and inbox, and every field must round-trip with null versus absent preserved. |
| REST reads | R1–R146 | Pagination at cursor boundaries, every search filter, pins paging, thread and forum listing with tags, member, role and channel reads. |
| Gateway and live state | G1–G443 | Resume after a forced disconnect, re-identify after restart, dispatch coverage for create, update, delete, bulk delete, reaction add and remove, thread and channel changes, and role and permission changes. |
| Unread and access | N1–N153 | Unread and mention counts across mute settings, channel types and the bot DM. Revoking `e2e-access` must remove `#e2e-restricted` from history, search, previews and pending responses. |
| MCP contract | T1–T125 | Tool defaults, limits, paging and errors against real data, and `freshness`, `coverage` and `origin` that are honest after a restart. |
| Writes | W1–W94 | Only in `#e2e-sandbox`: send with nonce dedup, reply, attachments, edit, delete, reactions, pins and threads. The bot confirms each effect, and duplicate prevention is checked by repeating a send with the same `request_id`. |
| Hosted runtime | RUNTIME.md | The Worker and `AccountInbox` against Pantheon: cold time to first usable rows, warm read and history-miss p50/p95, Discord calls per read, resume after idle, revocation, and webhook delivery with stable IDs. |

## Evidence

Each run writes `docs/target/evidence/live/<date>-<run>.md` with:

- the commit, the binary path and Blaze version, and the credential class and transport
- per scenario: row IDs, PASS or FAIL, measured timings, Discord call counts, and the `retry_after` of any 429

Evidence is sanitized: harness markers and Pantheon-local snowflakes only. The
register cites the evidence file when it closes a row live. Fixture evidence and
live evidence stay separate, as BUILD.md requires.

## Setup checklist (one time, by the owner)

1. Create or choose the **test user account** and join it to Pantheon only.
   Store its token with `discord-mcp login` under a separate data dir
   (`DISCORD_MCP_DATA_DIR`), or as `DISCORD_MCP_E2E_TOKEN` for the run.
2. Create a **bot application** in the Discord developer portal. Invite it to
   Pantheon with Manage Channels, Manage Roles, Manage Threads, Manage
   Messages, Send Messages, Attach Files, Embed Links, Add Reactions and
   Create Polls. Provide its token as `DISCORD_MCP_E2E_BOT_TOKEN`.
3. Run `discord-e2e setup` once and confirm the pinned guild ID is Pantheon's.

## Exit checks

- `discord-e2e run --family V` passes V1–V4, and the register's "Not verified
  live" table cites the evidence.
- Every row that CAPABILITIES.md marks `live-required` has a PASS, or a
  recorded disposition explaining why the credential cannot exercise it.
- A hosted run against Pantheon records the p50/p95 and recovery measures that
  BUILD.md delivery order 5 requires.
