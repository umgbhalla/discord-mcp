# Hosts

How the one engine (`discord-client` plus `discord-mcp-server`) runs on its
hosts. [RUNTIME.md](RUNTIME.md) stays the storage and sync design. This file
decides what differs per host.

| Host | Process | Store | Lifecycle (`inbox::wake::Policy`) |
|---|---|---|---|
| Native stdio | One process per MCP client | Local SQLite in `DISCORD_MCP_DATA_DIR` | `ALWAYS_ON` while the client is attached |
| Local headless | One long-lived process serving many local clients | The same local SQLite | `ALWAYS_ON` |
| Hosted | Worker in front of one `AccountInbox` Durable Object per account | The object's SQLite | `ON_DEMAND` (10-minute active window) |

Status: all thirteen questions (Q1–Q13 in [PROGRESS.md](PROGRESS.md)) are
decided below, each with its evidence, the tasks it constrains, and its exit
check.

## Q1. One writer per account per host; hosts are independent

**Decision.** Each host owns its own store, its own Gateway session and its
own revision and cursor space. Hosts never share a checkpoint, a resume
cursor or a writer generation. If an account runs natively and hosted at the
same time, it has two Gateway sessions and two stores. Neither host reads the
other's store.

Within one host, exactly one writer runs per account:

- **Native and headless:** the file lease `gateway-writers/{account}.lock`
  (`gateway/writer.rs`, `Writer::claim_in`). A second process fails with
  "another live Gateway writer owns account". This is why headless exists: one
  process holds the lease, and every local client reads through it.
- **Hosted:** the object name `inbox:v1:{installation}:{account}` is the lease,
  because Cloudflare runs one instance per name.

On both hosts, `Store::claim_writer` (`store/checkpoint.rs`) raises the writer
generation on every claim. A new credential digest also wipes the checkpoint,
projection and jobs and raises the credential and session generations. Writes
from an older generation are rejected.

**Why.** A shared checkpoint would need cross-host leases, which neither
platform has. Two sessions cost only Gateway connection budget, and Discord
already allows them for a user account.

**Constrains.** H3/H4 (restart resumes from *this object's* checkpoint). The
RUNTIME rule "point clients at one account service for one snapshot" means
"use one host", not "share stores".

**Exit check.** The `restart` journey sends Resume with the checkpoint's
session and sequence, and the native lease test rejects a second writer.

## Q3. Headless lifecycle

**Decision.**

- **Serve mode.** `discord-mcp serve` runs one process with `Policy::ALWAYS_ON`.
  It claims the writer lease at start and serves MCP to local clients. The
  transport is open (Q2/Q4): a loopback listener is the default, and stdio
  stays the per-client mode.
- **Drain on SIGTERM or SIGINT.**
  1. Stop accepting MCP requests and finish those in flight, with a 5-second
     bound.
  2. Close the Gateway with a non-1000/1001 code. A 1000 or 1001 close ends
     the session on Discord's side; any other code keeps it resumable.
  3. Flush the checkpoint.
  4. Release the lease by dropping the `Writer`.

  The next start then Resumes, as the hosted object does after a restart.
- **Restart after halt.** Halts (Gateway rate limit, rejected credential) live
  in memory, so a restart retries. That is safe only because the supervisor
  backs off. The service unit adds its own delay: launchd `ThrottleInterval`
  or systemd `RestartSec` set to at least
  `DISCORD_MCP_GATEWAY_MAX_BACKOFF_SECS`. Persisting halts is part of Q8.
- **Status.** `discord-mcp status` reports the login. Health (`ready`,
  `syncing`, halted with a reason) comes back in tool responses, as it does on
  the hosted object. A separate status endpoint waits for Q2.
- **Unit files.** A user-level launchd plist and a systemd user unit, each
  with `KeepAlive`/`Restart=on-failure` and the delay above, ship with the
  serve mode.

**The hosted analogue has no drain hook.** An object can be evicted at any
time. So the hosted checkpoint must already be durable when a dispatch is
acknowledged: it is written in the same transaction as the reducer ops
(`activity.rs`, checkpoint transaction). Eviction must never lose more than
the events after the last committed sequence.

**Constrains.** H3/H4: a restart Resumes, and an eviction reconnect Resumes
when the checkpoint is still inside Discord's resume window. The headless
build (serve mode, drain, units) starts after the slice is green.

**Exit check.** Hosted: the `restart` journey. Headless, when it is built: a
test that sends SIGTERM to `serve` and checks that the next start sends
Resume, not Identify.

## Q6. Installation and account resolution

**Decision.**

- **Key.** The object key is `inbox:v1:{installation}:{account}`.
  `installation` comes from `INSTALLATION_ID` (default `default`). `account`
  is the configured `DISCORD_ACCOUNT_ID`. The key is never derived from the
  token: a token-digest key (the retired `AccountReads`) orphans the store on
  every rotation.
- **Verification.** The Worker routes by configuration. The object verifies:
  - `Account::open` refuses any account other than the configured one.
  - A READY whose user is not the configured account makes the object
    terminal.
- **Reads after activation.** A matching credential digest proves the
  credential, not the account's current access to each channel, which may
  have changed while the object was evicted. So, per RUNTIME.md fast read
  path 2, the first read after activation answers at once with `stale` or
  `syncing` and protected rows withheld. The object Resumes from its
  checkpoint (Q1), and once replay verifies the session it serves the stored
  cache without refetching known history. A different digest (rotation, also
  fenced by `claim_writer`) or no digest (first start) needs a fresh session.
- **Multi-account.** One object per `(installation, account)`. The Worker
  gets an installation-to-accounts map (a var or secret) and a per-account
  credential secret, and routes by the account the MCP caller names, or by the
  single configured account. This is out of the slice: the slice is one
  installation with one account.
- **Inbox switch.** The inbox is selected by `INBOX_ENABLED` alone (A12). A
  configured account ID without it does not enable the inbox.

**Constrains.** H8 (idle restart). The `eviction` journey checks it: first
read 22 ms with rows withheld, first usable rows 73 ms after Resume, and the
Gateway upgrade as the only upstream call (2026-11-28).

**Exit check.** The `eviction` journey (withheld, then cached rows after
Resume, no history refetch) and the `revoked-access` journey (still PASS: a rejected credential
stops reads).

## Q12. Sync policy per host

**Decision.**

- **Hosted.** `Policy::ON_DEMAND`. The active window is 10 minutes
  (`ACTIVE_WINDOW_MS`) and recovery runs every 60 s (`RECOVERY_MS`).
  `last_request` is persisted, coalesced to once per recovery interval; alarms
  always persist it. One durable alarm covers the earliest due recovery,
  preload or repair, and a duplicate alarm reuses the armed wake.
  - Within the window, after eviction: reconnect and Resume from the
    checkpoint.
  - After the window: close the socket and sleep. The next request answers
    promptly with rows withheld and starts a Resume; cached rows return once
    the session is verified (Q6).
- **Native and headless.** `Policy::ALWAYS_ON`. A timer is needed only for
  due jobs, and the supervisor owns recovery.
- **Instrumentation.**
  - Every inbox read records upstream calls and latency. The journeys already
    measure both through the proxy.
  - S4 records cold-start time, warm p50/p95 and upstream calls per read for
    one deployed account, in `docs/target/evidence/`.
  - The 10-minute window stays until those numbers say otherwise.
- **Continuous observation.** Keeping the socket open while the user is away
  happens only for an explicit event-latency requirement, because an outbound
  Gateway WebSocket cannot hibernate.

**Constrains.** H7 (warm reads), H8 (idle restart), S4 (numbers).

**Exit check.** `inbox::wake` tests (8) pass. The `eviction` journey passes.
The S4 evidence file exists.

## Q2. Local store sharing for headless

**Decision.** The running process holds the store. Nothing else opens a
store while that process is alive.

- **Native today.** `NativeDb::open` takes the lock `inbox-{account}.lock`.
  The `inbox` CLI (`session/local_inbox.rs`) takes the same lock, so it works
  only on an idle store and fails while a server runs.
- **Clients.** Headless `serve` exposes MCP on a loopback HTTP listener
  (Q4). Local clients connect there instead of spawning their own stdio
  process, so every client reads one snapshot from one writer.
- **`inbox` CLI.** Read-only commands work beside a running instance without
  going through it.
  - `inbox list` scans the data directory.
  - `inbox info` and `inbox export` open the database read-only, without the
    lease, when a running stdio or `serve` process holds it. SQLite WAL gives
    a reader a consistent snapshot beside the one writer, and `VACUUM INTO`
    exports from a single read transaction.
  - `inbox delete` still needs the lease, so it is refused while an instance
    runs.
- **No IPC read proxy.** MCP clients use the listener; maintenance reads use
  WAL. A Unix socket is only a fallback where loopback TCP is unavailable.

**Constrains.** X5 (new, headless serve) and the CLI rework.

**Exit check.** The unit test `export_and_delete_only_the_selected_idle_account`:
while a writer holds the store, `info` and `export` succeed and `delete` is
refused. A second stdio process still fails with the lease error.

## Q4. One HTTP MCP implementation

**Decision.**

- **Native.** Headless serves rmcp's streamable HTTP transport. rmcp is
  already the native router (`rmcp = "3.9"`), so the native host has no second
  dispatcher.
- **Worker.** The Worker keeps `protocol.rs` (legacy) and `modern.rs`. rmcp is
  gated behind `discord-mcp-server`'s `native` feature, and the Worker builds
  without it; porting rmcp's HTTP transport to Workers I/O is not worth a
  second runtime.
  Both share `discord_mcp_server::contract` (tool list, schemas, errors) and
  `reads` (behaviour) since A11.
- **One check for both.** The `protocol` journey's assertions become a
  transport-neutral script, run against the Worker and against `serve`:
  negotiation, tool-list parity and -32602 errors.
- **`serverInfo`.** The name is `discord-mcp` on every host. The version is
  the crate version, and the host goes in `serverInfo.title`.

**Constrains.** X5 (serve transport) and B-rows on protocol parity.

**Exit check.** The `parity` journey runs the Worker and a native `serve`
(with no credential) and requires every hosted tool to exist natively with an
identical input schema, output schema and annotations. Native lists more
tools (its native-only surface), so the lists themselves differ by design.
PASS on 2026-11-28: 16 shared tools.

## Q5. MCP authentication

**Decision.**

- **Hosted.** A bearer secret per installation, `MCP_ACCESS_TOKEN`, compared
  in constant time (`lib.rs`, SHA-256 then `ct_eq`). The Worker also checks
  `Origin`, requires `POST`, and only serves `/mcp`. Rotation means setting a
  new secret; old sessions fail at once. Multi-account (Q6) gives each
  installation its own secret, never one shared across installations.
- **Headless.**
  - The listener binds `127.0.0.1` only.
  - On first start, `serve` writes a random token to
    `DISCORD_MCP_DATA_DIR/serve.token` with mode 0600, and clients send it as
    a bearer.
  - The same `Origin` check applies, which blocks DNS rebinding from a
    browser.
  - Non-loopback binding is refused.
- **stdio.** No authentication: the parent process owns the pipe.

**Constrains.** X5. For the hosted service, nothing changes.

**Exit check.** Each of these is refused:
- a missing or wrong bearer: 401 on both hosts
- a cross-origin request: 403
- a non-loopback bind

## Q7. Secrets, rotation and rejected-token alert

**Decision.**

- **Where the Discord credential lives.**
  - Hosted: the `DISCORD_TOKEN` secret. The object re-reads it on every
    activation through `CredentialWatch`, so a rotated secret is picked up on
    the next request or alarm with no redeploy.
  - Native: the keychain, or `DISCORD_TOKEN`.
- **A rejected token is the same event on both hosts.** It comes from REST
  401 or Gateway close 4004 (`CloseAction::RejectCredential`).
  - The host stops syncing (`terminal`).
  - It persists the rejection (Q8).
  - Every tool response carries `credential_rejected`.
- **Alerting.**
  - Hosted: a structured `console_error` line with a stable code, which
    Workers Logs can alert on. It is also a delivery event when a webhook
    destination is configured (Q10).
  - Native: the tool response and the stderr log.
- **No token ever reaches a log, a response or the store.** Only
  `token_digest` is stored.

**Constrains.** H2 (fencing on rotation, partial), B-rows on credential
status.

**Exit check.**
- Rotating the hosted secret fences pending jobs. The store test
  `credential_rotation_bumps_generations_wipes_resume_and_rejects_late_pages`
  already passes.
- A 4004 close yields a persisted `credential_rejected` that survives
  eviction (journey to add under H2).

## Q8. Which halts persist

**Decision.**

| Halt | Native today | Hosted today | Target (both) |
|---|---|---|---|
| Rejected credential | Durable: `reject_generation` removes the keychain login or records the rejection in the data dir | Persisted in the store's `halt` table (H12) | Done on both hosts; cleared only by a new credential |
| Gateway rate limit or throttle close | `End::Halt`, in memory; the account is unknown before READY, so it cannot go in the account store; the unit restart delay (Q3) bounds retries | Persisted `cooldown` with `retry_at` from the typed upgrade error (`platform::RateLimited`) or a 4008/4015 close; the alarm is armed for its end (H12) | Hosted done; native stays in memory |
| Writer fenced | Lease error | `terminal` in memory | Not persisted: a fenced writer is replaced, and the new one claims |
| Account mismatch | n/a | Persisted `account` halt (H12) | Cleared by a new credential |
| Sequence gap, invalid session | Reconnect | Invalidate checkpoint | Not a halt |

Persisted halts go in the store's `halt` table (schema 23), so both backends
share the code.
Waking from an alarm or a restart then never retries a rejected token or
reconnects during a Gateway cooldown. The `HTTP 429` string match in `run_gateway` is gone: the upgrade returns a
typed `platform::RateLimited`.

**Constrains.** H4, H5 (an alarm never retries a persisted halt), X-rows.

**Exit check.** A journey checks that a rejected credential, followed by
eviction and an alarm, makes zero upstream calls. A native test checks that
a halted store stays halted after a restart until its condition clears.

## Q9. Rate-limit budget

**Decision.**

- **Foreground first.** MCP reads never wait behind background work.
  - Background jobs (preload and repair, `store/jobs.rs`, claimed by
    priority) run only between requests: one job per wake, with
    `BACKGROUND_PAUSE_MS` (300 ms) between pages.
- **Per-route buckets.** Track buckets by Discord's `X-RateLimit-Bucket` and
  honour `retry_after`.
  - A 429 on a background job persists the deadline on the job row
    (`next_attempt`), so the alarm reschedules it instead of spinning.
  - A global 429 pauses all background work until the deadline. Foreground
    requests return the typed rate-limit error (`ToolFailure::from_error`
    keeps `retry_after`).
- **Cost by host.**
  - Always-on native spends budget continuously, but only on due jobs.
  - On-demand hosted spends nothing while idle: alarms wake only for due
    work (Q12).

**Constrains.** H5 (persisted rate-limit deadlines on jobs) and H9.

**Exit check.** In a journey where the fixture returns 429 on the history
page, the job's next attempt moves to `retry_after` and the next alarm is not
earlier. Inbox reads during the cooldown make zero calls.

## Q10. Activity and webhooks

**Decision.**

- **Writes.** The activity and outbox tables are engine state
  (`discord_client::inbox::activity`, A12). Rows are written in the same
  transaction as the Gateway checkpoint, with stable event IDs.
- **Delivery is per host.**
  - Hosted delivers from the account object's single alarm. The webhook code
    (`cloudflare/src/webhook.rs`: lease 30 s, 8 attempts, 8 per wake) runs as
    one more job kind under the same wake policy. A second timer is not
    allowed.
  - Native delivery is not planned. Native callers poll `discord_inbox`.
- **Wiring.** `webhook.rs` is not yet called from `AccountInbox`. Wiring it
  into `alarm()` as a due-job source is C3 work.
- **Inbound application events on hosted** (interactions, app webhooks) are
  out of scope. The hosted surface is a user-account reader.

**Constrains.** C3 (X-rows on delivery), H5 (one alarm for all job kinds).

**Exit check.** An interrupted delivery retries with the same event ID. A
revoked scope's events are never sent (BUILD order 4).

## Q11. Write surface per host

**Decision.**

- **Hosted.** Read-only: `Surface::Read`, plus `InboxRead` behind
  `INBOX_ENABLED`. No write tool is listed or dispatched.
- **Native and headless.** Writes stay behind explicit opt-in
  (`NativeReply` needs `DISCORD_MCP_INBOX` and `DISCORD_MCP_INBOX_REPLY`).
- **Reply journal.** The journal (`store/replies.rs`: fingerprint, nonce,
  state) lives in the one store that the writer owns. Under headless, every
  client goes through that one process, so the journal dedupes across clients
  by fingerprint. Under stdio, the lease makes a second process fail, so no
  two journals ever exist for one account.
- **Hosted writes,** if ever added, would come through a separate surface
  with its own authentication scope (BUILD order 3), not by widening the read
  token.

**Constrains.** None in C1. A future write surface reopens this question.

**Exit check.** `hosted_tools(true)` lists no write tool (contract test).
Two headless clients sending the same reply produce one Discord send.

## Q13. Evidence paths

**Decision.**

- Evidence goes in `docs/target/evidence/{host}/{YYYY-MM-DD}-{check}.md`,
  where `host` is one of `native`, `headless`, `hosted-fixture`,
  `hosted-deployed` or `live`. Pantheon keeps `docs/target/evidence/live/`
  (E2E.md).
- Each file records:
  - the commit
  - the tool versions
  - the command
  - the raw result lines
  - the measure: p50 and p95, upstream calls, rows and bytes when measured
- Fixture journeys keep `cloudflare/emulation/journeys/RESULTS.md` as their
  running log, and each S or H closure copies its lines into an evidence
  file.
- Deployed measures (S4, BUILD order 5) go under `hosted-deployed/`.

**Constrains.** S4, S5 and every `done` row from here on.

**Exit check.** The directory exists with the first fixture evidence file,
and every H row marked `done` cites one.
