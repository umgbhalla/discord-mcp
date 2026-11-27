# Discord crate and runtime build plan

Build a reusable Discord Rust crate, then give it a persistent runtime for
inbox, history, activity, and event delivery. Native stdio and hosted HTTP MCP
use the same Discord models and policies. A user can open a verified warm
inbox, page older history on demand, and tell what the runtime has actually
synced. The [runtime design](RUNTIME.md) specifies storage, hosting, and networking.
Task state and the current entry point are tracked in [PROGRESS.md](PROGRESS.md).

## Starting point and review order

1. Read the [parity register](requirements/README.md) and
   [desktop acceptance surface](requirements/06-app-surface.md). The register
   records 1,350 rows, with 1,127 open and 223 with no recorded gap. The desktop
   trace is one observed session. Record the credential class, transport, and
   evidence for each feature before using that trace to close a row.
2. Trace the affected code and tests for each batch. Start with the
   [shared store](../../crates/discord-client/src/inbox/store.rs),
   [inbox reads](../../crates/discord-client/src/inbox/read.rs),
   [native Gateway](../../crates/discord-client/src/gateway/mod.rs),
   [tool contract](../../crates/discord-mcp-server/src/contract.rs), and
   [hosted inbox](../../cloudflare/src/inbox.rs). Native SQLite, a SQLite
   Durable Object, the portable reducer, and opt-in inbox tools already exist.
3. For each open row, record the user-visible consequence, chosen interface,
   applicable credential and host, and acceptance check. Reproduce defects in
   existing tools first. Record a scope decision explicitly if a row conflicts
   with passive reads, credential capabilities, or the audit's identity-layer
   exclusions. Keep the row and its evidence in the register. A fixture result
   and a live result answer different acceptance questions.

Hosted behavior has been exercised in local Wrangler emulation. The 2026-11-27
native live read run recorded 23 ms for a warm 100-row inbox, 3 ms for a cached
history page, and 543 ms for an upstream history page. These are individual
observations recorded in the local inbox handoff
(`.baton/2026-11-26-discord-inbox.md`). Hosted latency, Cloudflare-to-tailnet
reachability, and the recovery behavior proposed here still need measurement. See the
[existing emulation scenarios](../../cloudflare/README.md#local-emulation) and
the [recorded live checks and gaps](README.md#not-verified-live).

## Work packages

The ranges below assign every requirement to a package. The register remains
the detailed checklist. Work on a package may land in several changes.

| Package | Audit requirements | Build and verify |
|---|---|---|
| 1. Account and session foundation | [A1-A63](requirements/05-tools-auth.md#a-auth-session-and-platform), [G1-G60 and G117-G136](requirements/03-gateway.md#41-connection-encoding-compression-heartbeat-resume-and-reconnect) | Fix credential and CLI lifecycle defects. Document capability by credential class. Share Gateway supervision for heartbeat, close codes, resume, and re-identification. Add additive schema migrations, credential and writer fencing, and cross-host transport fixtures. Simulate dropped heartbeats, rollback, invalid sessions, and replay after restart. |
| 2. Message data and REST reads | [M1-M326](requirements/01-message-metadata.md), [R1-R146](requirements/02-rest-endpoints.md#reads) | Preserve structured message fields, types, flags, mentions, attachments, embeds, components, polls, reactions, and stickers through REST, Gateway, and cache. Keep rendering and previews at the adapter boundary. Fill pagination, filters, search context, pins, mentions, threads, and remaining guild, channel, member, user, and application reads. Exercise null versus absent fields, unknown values, cursor boundaries, and marked search hits on each supported path. |
| 3. Live state and inbox semantics | [G61-G116 and G137-G443](requirements/03-gateway.md#42-gateway-send-opcodes-and-identify-fields), [N1-N153](requirements/04-unread-state.md) | Map Gateway operations to observed runtime features. Cover handled and missing dispatches, READY and supplementary data, and the state needed for read markers, mentions, mutes, membership, relationships, and visibility. Prioritize events that affect access or corrupt cached results. Distinguish unknown counts from zero, and test edits, deletions, duplicate events, thread and DM access, and permission loss across all reads. Review capability and identity rows against the existing scope rules. |
| 4. MCP parity and performance | [T1-T125](requirements/05-tools-auth.md#t-mcp-tools) | Use shared request and response contracts for stdio and HTTP. Fix documented tool defaults, limits, parameters, annotations, errors, paging, and protocol behavior. Batch inbox hydration and remove repetitive alarm writes from warm reads. Preserve existing wire behavior where a change does not require a new contract. Compare tools/list, valid and invalid invocations, authorization, and warm, cold, and miss timings. |
| 5. Explicit writes | [W1-W94](requirements/02-rest-endpoints.md#writes) | Build typed writes in the crate by capability group, from message, attachment, and reaction operations to account and guild actions. Keep current hosted MCP read-only. Any explicit mark-read operation needs its own supported contract and acceptance check. Test request construction, permissions, confirmed versus ambiguous outcomes, and duplicate prevention for non-idempotent sends. |
| 6. Hosted runtime and integrations | [Runtime requirements](RUNTIME.md), with dependencies on packages 1-4 | Finish durable checkpoint, bounded jobs, cached reads, and observed activity. Add outbound webhook delivery and a separate inbound application webhook endpoint when integrating a supported event type. Prove lifecycle, placement, and optional private routes in fixture and hosted environments. |
| 7. Live end-to-end on Pantheon | [E2E target](E2E.md), V1–V4, and every row that [CAPABILITIES.md](CAPABILITIES.md) marks `live-required` | Build the dev-only `discord-e2e` harness. A counterpart bot arranges state in the Pantheon server, and the client under test reads it through MCP over stdio and hosted HTTP, black box. Enforce the Pantheon allowlist, passive reads, and writes only in `#e2e-sandbox`. Record sanitized evidence per scenario. Close live-required rows only with a passing scenario or a recorded disposition. |

The desktop acceptance surface also contains protocol plumbing and side effects.
Use it to check exposed behavior. Reading the inbox or preloading history must
leave Discord read markers and settings alone. Keep text metadata separate from
client identity, telemetry, and deployment networking. An observed desktop
endpoint is evidence of behavior. Support depends on the chosen credential and
upstream capabilities. [Audit scope and intentional behavior](README.md)

## Delivery order and exit checks

| Order | Deliverable | Exit check |
|---|---|---|
| 1 | Review the first vertical slice. Cover message listing, unread and mentions, cached history, and the account Gateway lifecycle. Cross-check the remaining audit rows by package before broad feature work. | A reproducible fixture and row IDs for every included behavior. A recorded disposition for conflicts and capabilities the selected credential cannot exercise. |
| 2 | Make the same slice fast and resumable on native SQLite and `AccountInbox`. Implement checkpoint and job storage, batched page reads, and an alarm that sleeps between due work. | Old databases open after migration. Duplicate events and alarms are harmless. Crash before commit repeats the work. Crash after commit resumes after it. Verified warm reads make zero Discord calls while a backfill is queued. |
| 3 | Expand message models, REST and Gateway capabilities, unread rules, and tool contracts by feature family. Deliver explicit writes through a separate surface. | Each closed row has passing evidence for the measured behavior. Existing contract snapshots pass unless the change intentionally versions or adds a contract. Native and Worker fixture runs agree where they share a feature. |
| 4 | Add observed activity and delivery with stable event IDs. Exercise the default hosted route and any selected private route. | An interrupted delivery retries with the same ID. Revoked scope content stays out of search, cached pages, pending responses, and unsent webhooks. The idle default does not open a Gateway without demand or due sync work. |
| 5 | Activate an isolated hosted account, then validate the intended production configuration. | Record cold time to first usable rows, warm read and history miss p50/p95, Discord calls, SQL rows and bytes, reconnect outcomes, and DO active duration. Demonstrate migration and rollback before wider rollout. |
| 6 | Run the Pantheon harness for V1–V4, then for each family as it lands, natively and against the hosted Worker. Run writes only in `#e2e-sandbox`. | V1–V4 pass with evidence cited in the register. Every `live-required` row has a PASS or a disposition. The hosted run records the measures in order 5 against Pantheon. |

Keep crate ownership in [AGENTS.md](../../AGENTS.md). Run the workspace checks
in the [root README](../../README.md#development), including `deslop-please`
after structural changes. Build the Worker with `worker-build --release --locked`
and run its fixture journeys for restart, rollback, eviction, and protocol
compatibility. Record deployment, live Discord behavior, and the artifact or
fixture that produced the result separately. Live behavior is recorded by the
[Pantheon harness](E2E.md) in `docs/target/evidence/live/`. This document does not close any
requirement or record a new hosted verification.
