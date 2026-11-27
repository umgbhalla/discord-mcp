# Hosts

How the one engine (`discord-client` plus `discord-mcp-server`) runs on its
hosts. [RUNTIME.md](RUNTIME.md) stays the storage and sync design. This file
decides what differs per host.

| Host | Process | Store | Lifecycle (`inbox::wake::Policy`) |
|---|---|---|---|
| Native stdio | One process per MCP client | Local SQLite in `DISCORD_MCP_DATA_DIR` | `ALWAYS_ON` while the client is attached |
| Local headless | One long-lived process serving many local clients | The same local SQLite | `ALWAYS_ON` |
| Hosted | Worker in front of one `AccountInbox` Durable Object per account | The object's SQLite | `ON_DEMAND` (10-minute active window) |

Status: slice level (step S2 in [PROGRESS.md](PROGRESS.md)). Q1, Q3, Q6 and Q12
are decided below. Q2, Q4, Q5, Q7–Q11 and Q13 are open and listed at the end.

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

## Open (after the slice)

| ID | Question | Leaning |
|---|---|---|
| Q2 | Local store sharing for headless; how `inbox` CLI reaches a running instance | Loopback HTTP MCP from `serve`; the CLI calls it when the lease is held |
| Q4 | One HTTP MCP implementation for both HTTP hosts | rmcp streamable HTTP natively; the Worker keeps its dispatchers, with one contract test for both |
| Q5 | MCP authentication | Per-installation bearer for hosted; loopback plus a token file for headless |
| Q7 | Secrets, rotation signal, rejected-token alert | `CredentialWatch` on both hosts; the alert channel is open |
| Q8 | Which halts persist | Rejected credential and Gateway rate limit persist on both hosts |
| Q9 | Rate-limit budget | Per-route buckets, foreground before background |
| Q10 | Activity and webhooks | The store is in `discord-client` (A12); delivery stays host-specific |
| Q11 | Write surface per host | Hosted stays read-only; the reply journal is per store |
| Q13 | Evidence paths | `docs/target/evidence/{host}/{date}-{check}.md` |
