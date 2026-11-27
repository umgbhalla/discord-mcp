# Persistent Discord runtime

Use a Cloudflare Worker for authenticated HTTP MCP and a SQLite-backed
`AccountInbox` Durable Object per verified installation and Discord account.
The account object owns the hosted inbox, sync checkpoint, and job state. It
uses the embedded database for reads and wakes for requests or due work.
Gateway sync runs on demand. An account can be idle with no socket and still
retain its data. [Build plan](BUILD.md) · [SQLite storage API](https://developers.cloudflare.com/durable-objects/api/sqlite-storage-api/)

```text
HTTP MCP client --> Worker --> AccountInbox --> DO SQLite
                                   |
                                   +--> Discord HTTPS and Gateway (on demand)
                                   +--> due delivery jobs --> webhooks

Local MCP client --> stdio --> same Rust client/reducer --> native SQLite
```

## Service ownership and lifecycle

Per-host decisions (writer, headless lifecycle, account resolution, sync
policy) are in [HOSTS.md](HOSTS.md).

| Component | Responsibility |
|---|---|
| Root executable | Startup, CLI, configuration, and native stdio. |
| `discord-client` | Discord I/O, credential lifecycle, portable model and reducer, sync rules, and storage commands. Platform adapters supply network, clock, SQLite, and scheduling. |
| `discord-mcp-server` | Tool routing, schemas, annotations, and conversion between MCP and the client API. |
| Worker and account object | Worker authenticates and resolves the installation. The account object runs the hosted client against its own SQLite, applies scope access, and schedules work. The public MCP surface starts read-only. |

Use a stable installation and verified Discord account ID as the object key.
Keep Discord credentials and MCP authentication secrets in their respective
secret providers. A credential change fences pending jobs and reads and forces
reverification. Native and hosted stores each have their own revision and
cursor space. When multiple clients need one snapshot, point their reads at the
same account service. Keep the existing `ACCOUNT_READS` binding during the
transition. Legacy private cache entries must respect scope denial or bypass
cache before exposing the hosted inbox. [Current Worker setup](../../cloudflare/README.md)

On demand, attempt Gateway Resume while Discord accepts the checkpoint. Otherwise
start a new session, reestablish channel access, and reconcile known gaps.
Keep the existing ten-minute idle window as the initial setting to measure.
Close the socket after idle and treat its resume eligibility as uncertain.
Use the account's one durable alarm for the
earliest due recovery, backfill, or delivery job. Perform bounded work per
wake, checkpoint progress, and re-arm when work remains. A duplicate alarm
must be safe. Keep a recovery wake armed while starting work and repair an
absent wake on the next activation. Enable continuous observation only for an
explicit requirement on event latency while users are away. Outbound Gateway
WebSockets cannot hibernate. [Discord Resume](https://docs.discord.com/developers/events/gateway#resuming) · [DO alarms](https://developers.cloudflare.com/durable-objects/api/alarms/) · [DO WebSockets](https://developers.cloudflare.com/durable-objects/best-practices/websockets/)

## Database and recovery

Keep one writer and one SQL transaction per committed dispatch or bounded
contiguous batch. Fence asynchronous writes by credential generation, writer
generation, and channel access generation as applicable. Perform network I/O
outside SQLite transactions. Use the existing fixed-width text keys for
Discord IDs and use stable tie-breakers for paging.

| State | Build |
|---|---|
| Account and sync | Extend `owner` and `meta` or add a singleton checkpoint row. Store verified account, credential and writer generations, store revision, session ID, validated resume URL, last committed sequence, and last successful sync time. Commit the sequence with all projection effects, including for an accepted event with no projection change. A failed write or a gap cannot advance it. |
| Messages, access, and unread | Extend `scope`, `read_state`, `message`, and `mention` as parity work requires. Preserve absent versus null fields, unknown unread counts, edit order, and deletion markers. Apply access changes to history, previews, search, and in-flight responses together. Keep the data needed to fence late page writes until those writes can no longer arrive. |
| Coverage and pagination | Keep `coverage` intervals for verified history and track gaps after failed Resume. A search hit or a single Gateway event does not prove that its neighboring history is complete. Account-bound cursors preserve ordering. Recheck access on every page. |
| Scheduler | Add a durable job table with kind, scope, next cursor, priority, next attempt, and lease or equivalent claim. Coalesce identical page demand. Commit messages, coverage, and next cursor together. Prioritize foreground verification and history demand, then recent unread and mentions, then older pages. Persist upstream rate-limit deadlines. |
| Activity and delivery | Derive activity from committed events. Add a durable outbox for enabled subscriptions, with a stable event ID, destination, attempt, and next retry time. Keep the native explicit reply journal separate from webhook delivery. |

Use explicit additive SQL migrations on both backends. Wrangler's class
migrations provision the storage namespace. Application-level schema migrations
upgrade the data inside each object. Test opening populated old stores, an
interrupted upgrade, and an older reader facing a newer schema. Roll back by
disabling the new path and retaining the data and denial fences. If cache access
cannot be verified, withhold affected scopes. Cloudflare supports point-in-time
restore. After restore, reverify access and reconcile external sends before
resuming delivery. [Current schema](../../crates/discord-client/src/inbox/store.rs) · [Worker bindings](../../cloudflare/wrangler.toml) · [Point-in-time recovery](https://developers.cloudflare.com/durable-objects/api/sqlite-storage-api/#pitr-point-in-time-recovery-api)

## Fast read path

1. **Warm inbox.** Send one request from the Worker to the account object.
   Build the page with a bounded batch of indexed SQL reads in one transaction.
   Replace per-row lookups for scope, unread state, and preview. Fetch the
   fields needed to render the page. Keep current authorization checks and the
   cursor's stable ordering. A warm inbox makes zero Discord calls.
2. **Idle restart.** Return `syncing` or `stale` promptly when access evidence
   is missing. Withhold protected fields while verifying. Then serve the
   existing cache without refetching known history. Measure time to the first
   usable rows as well as time to the first response.
3. **Missing history or search.** Load one needed history page and share its
   fetch among matching requests. Preload recent items and extend coverage in
   the background. Keep upstream search while local coverage is partial. Use
   query plans and read counts to decide whether the current local scan needs
   SQLite FTS5. Keep FTS results behind the same access check.
4. **Routine housekeeping.** Keep the recovery alarm while work is active.
   Move redundant durable last-request and alarm writes off the warm-read
   path. Reuse an armed wake until the deadline needs to change. Keep job and
   dispatch batches small enough for reads to progress under load.

Run the account object near the main caller. Start with first-request
placement and measure before using a location hint. The primary read path is
Worker to account DO to embedded SQLite. D1 is an option for a future shared
read model whose freshness requirements allow asynchronous replication.
Measure Worker-to-object time, SQL and serialization, and Discord I/O
separately. Record p50/p95 for warm inbox, cached history, first usable rows
after idle, upstream history, and search. Record dataset size, RPC count,
upstream calls, rows read and written, bytes, queue age, and active duration.
Measure actual duty cycle before estimating DO spend. Capacity and index
decisions should use representative data. [Current hot path](../../crates/discord-client/src/inbox/read.rs) · [Placement](https://developers.cloudflare.com/durable-objects/reference/data-location/) · [DO pricing](https://developers.cloudflare.com/durable-objects/platform/pricing/) · [D1 replication](https://developers.cloudflare.com/d1/best-practices/read-replication/)

## Activity and webhooks

- **Observed activity.** Publish message, mention, and other chosen changes
  after commit. During idle periods, the service can report observations made
  after its next sync. An event gap remains visible even if a later history
  page restores the current messages.
- **Outbound subscriptions.** Commit the event and outbox entry together.
  Deliver asynchronously with a stable ID, retry and failure state. Recheck
  access before sending scoped content and cancel unsent deliveries on
  revocation. A receiver can deduplicate an event by ID. Add a separate queue
  consumer when fan-out or retry load needs independent capacity.
- **Inbound application webhooks.** Use a dedicated HTTPS Worker route for
  selected supported Discord application events. Verify Discord's request
  signature, accept durably before acknowledgment, and deduplicate retries.
  Keep this event source distinct from account Gateway coverage.

[Cloudflare delivery guarantees](https://developers.cloudflare.com/queues/reference/delivery-guarantees/) · [Discord webhook events](https://docs.discord.com/developers/events/webhook-events)

## Network paths and host choice

| Path | Target and proof |
|---|---|
| Default hosted ingress and egress | HTTPS MCP to Worker. The account object sends HTTPS REST and opens the Discord Gateway WebSocket on demand. Test both against the selected credential and record the access and recovery behavior. No TCP listener is required for these protocols. |
| Private ingress or private origin | If needed, use a separate `tailnet-do` networking object for private HTTP or TCP, or a fixed Workers VPC Service through Cloudflare Tunnel to one private origin. Enforce caller and origin authorization. Verify reachability, identity, and loss of access from the actual Worker or tailnet client. Keep networking alarms separate from account jobs. |
| Controlled Discord egress | If required, route through an explicitly configured, scoped proxy on an approved host. Test Discord REST and Gateway upgrade, Resume, and failure behavior independently. A required route fails closed on proxy outage. `tailnet-do` advertising itself as an exit node serves the opposite traffic direction. Its buffered HTTP API does not establish a Gateway streaming path. |
| Public raw TCP or gRPC | Add a Worker `connect()` route only for a selected TCP client or origin protocol. Public ingress uses Spectrum with a Worker origin. HTTPS MCP and webhook ingress use the normal HTTP handler. |
| Native transport host | Use a supervised Rust process when native networking or host-level egress is required. Hyperion is a private-host candidate. If the account object remains the writer, the runner submits typed batches fenced by writer generation. If the native process becomes the authority, move clients and data explicitly and invalidate old cursors. A Cloudflare Container is another native host option. Treat its local disk as ephemeral by default. |

The Tailscale CLI inspection on 2026-11-27 confirmed private Serve and SSH
paths on Hyperion and Beam from Nemesis on the LAN. It found no available
exit node or advertised subnet route for Nemesis. Cloudflare-origin
reachability, proxy egress, remote latency, and production recovery remain
unverified. [tailnet-do](https://github.com/littledivy/tailnet-do) · [Workers VPC Services](https://developers.cloudflare.com/workers-vpc/configuration/vpc-services/) · [Inbound TCP](https://developers.cloudflare.com/workers/runtime-apis/handlers/connect/) · [Container lifecycle](https://developers.cloudflare.com/containers/concepts/architecture/)
