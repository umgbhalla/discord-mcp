# Progress and task tracker

The working list for the [build plan](BUILD.md) and [runtime design](RUNTIME.md).
BUILD.md and RUNTIME.md say what to build; the [register](requirements/README.md)
holds the per-requirement checklist; this file tracks the tasks that get there,
in critical-path order, with their state. [E2E target](E2E.md)

**Goal.** A persistent Discord account service: an authenticated HTTP MCP Worker
in front of one SQLite-backed `AccountInbox` Durable Object per verified
installation and account, sharing one Rust client and reducer with native stdio.
It syncs on demand, sleeps when idle without losing data, serves a verified warm
inbox with zero Discord calls, pages history on demand, publishes observed
activity and webhooks, and is proven against Discord on Pantheon.

## How to use this file

- One row per task. IDs are stable; never reuse one.
- Status: `done` (exit check passed, evidence cited), `partial` (code exists,
  exit check not yet passed or not yet run), `todo`, `blocked` (needs an owner
  action, named in the row), `dropped` (with the reason).
- A task is `done` only when its exit check passes and the evidence (test,
  fixture journey, live evidence file, measurement) is cited in the row.
- Update this file in the same commit as the work. Register rows still close in
  the register; cite them here by range.
- Orchestration programs (the `codex-lane-orchestrator` skill) take their lanes
  from the `todo` and `partial` rows of the current phase.

## Snapshot (2026-11-28, `main` at 1e6f23e)

- Register: **584 / 1,350 rows verified met** (each survived two adversarial
  verification lenses); refuted claims carry their reason in the Disposition cell.
- Verified against fixtures only. No live Pantheon run. Worker never deployed:
  local Wrangler emulation only.
- All lane work merged; no open branches or worktrees.

| Register | Met / total |
|---|---|
| 01 Message metadata | 170 / 326 |
| 02 REST (reads 58 / 146, writes 0 / 94) | 58 / 240 |
| 03 Gateway | 156 / 443 |
| 04 Unread and notification state | 118 / 153 |
| 05 Tools (T) and auth/platform (A) | 82 / 188 |

## Critical path

```text
P1 first vertical slice (native)                           mostly done
 └─ P2 slice fast + resumable on native SQLite AND AccountInbox   ◀ ENTRY POINT (H0)
     ├─ P3 breadth needed by the service (access, READY, store, reading)
     ├─ P4 activity + webhook delivery (needs P2 checkpoint, jobs, alarm)
     └─ P5 activate one isolated hosted account, measure, migrate + roll back
         └─ P6 Pantheon live: V1–V4, then per family, native + hosted
side tracks (not on the core path): writes (W), private networking (NET), breadth tail
```

## Entry point

**H0, the hosted slice baseline.** Run delivery order 2's exit checks against
`AccountInbox` as it stands and record a fact table. Nobody has done this yet,
so every hosted task below is `partial` or `todo` until H0 says otherwise.
H0 creates no new features. It turns "code exists" into "check passes" or a
named gap, and each gap becomes the next H task. Start here:

1. Run the existing journeys on current `main` (`cloudflare/emulation/journeys/run.sh`:
   cold start, restart, eviction, rollback, revoked access, protocol) and compare
   with their last recorded results in `cloudflare/emulation/journeys/RESULTS.md`.
2. For each order-2 exit check, add or locate a fixture journey and record PASS,
   FAIL or MISSING, with the journey name, in the H0 row.
3. Split each FAIL or MISSING into its own H task, then start the first one.

## P2: hosted account service core (BUILD package 6, delivery order 2)

| ID | Task | Depends | Status | Exit check | Pointers |
|---|---|---|---|---|---|
| H0 | Baseline: run order-2 exit checks on `AccountInbox`, record PASS/FAIL/MISSING per check | — | todo | Fact table in this row, one journey per check | `cloudflare/emulation/journeys`, `cloudflare/src/inbox.rs` |
| H1 | Account object identity: installation + **verified** account ID; reject a credential whose account differs from `DISCORD_ACCOUNT_ID` | H0 | partial | Mismatched credential refused before any read; key `inbox:v1:{installation}:{account}` | `cloudflare/src/lib.rs` (object name), `store/checkpoint.rs` `claim_writer` |
| H2 | Generation fencing: credential, writer and access generations fence async writes, pending jobs and in-flight reads; credential change forces reverification | H1 | partial | Late page write after credential or access change is discarded; test | `store/checkpoint.rs` `Fence`, `store/apply.rs:400`, `cloudflare/src/inbox.rs:307` |
| H3 | Durable sync checkpoint: session ID, validated resume URL, last committed sequence committed with all projection effects (also for no-op events); a failed write or gap cannot advance it | H2 | partial | Crash before commit repeats work; crash after commit resumes after it | `gateway/protocol.rs` (`resume_gateway_url`), `store/checkpoint.rs` |
| H4 | On-demand Resume, else new session, re-establish access, reconcile gaps; ten-minute idle window then close and mark resume uncertain | H3 | partial | Resume journey and invalid-session journey both pass; gap recorded in coverage | `cloudflare/src/inbox.rs` gateway task |
| H5 | Durable job table + one alarm: kinds (recovery, backfill, delivery), scope, cursor, priority, next attempt, lease; coalesce identical demand; persist rate-limit deadlines; bounded work per wake, re-arm; duplicate alarm harmless; recovery wake kept armed | H3 | partial (preload and mention jobs with leases only) | Duplicate alarm and crash-mid-job journeys pass; priorities ordered as RUNTIME.md | `store/jobs.rs`, `store/jobs/repair.rs`, `cloudflare/src/inbox.rs:219` |
| H6 | App-level additive migrations on both backends; populated old store opens; interrupted upgrade; older reader facing newer schema refuses safely | H0 | partial | Three migration journeys pass on native and DO | `store/migrate.rs`, `native_db.rs`, `activity.rs:159` |
| H7 | Warm read path: one Worker→object request, batched indexed SQL in one transaction, no per-row lookups, zero Discord calls; durable last-request/alarm writes off the warm path | H5 | partial (native batching landed) | Warm inbox journey asserts 0 upstream calls with a backfill queued | `inbox/read`, `cloudflare/src/inbox.rs` |
| H8 | Idle restart: `syncing`/`stale` when access evidence is missing, protected fields withheld while verifying, then serve cache without refetching known history | H4, H7 | todo | Journey measures time to first usable rows and checks withholding | RUNTIME.md "Fast read path" |
| H9 | History miss and search: one shared page fetch per need, background coverage extension, upstream search while coverage is partial; decide FTS5 from query plans | H5 | todo | Concurrent identical misses make one upstream call | `inbox/coverage.rs` |
| H10 | Scope denial on legacy `AccountReads` cache before the hosted inbox is exposed; keep `ACCOUNT_READS` during transition | H2 | partial | Revoked scope never served from legacy cache; journey | `cloudflare/src/cache.rs` |
| H11 | Restore path: after point-in-time restore, reverify access and reconcile external sends before delivery resumes | H6, X2 | todo | Restore journey (emulated) passes | RUNTIME.md "Database and recovery" |

## P3: breadth the service depends on (BUILD packages 1–4)

Critical subsets only; the rest is in the breadth tail below.

| ID | Task | Depends | Status | Exit check | Register |
|---|---|---|---|---|---|
| B1 | Access-affecting dispatches: permission loss, channel/thread delete, role change, member removal, guild leave purge history, search, previews and pending responses | H2 | todo | Revocation journey on native and hosted | subset of G137–G443 (4.5), N 5.5 |
| B2 | READY data the inbox needs: read states, partial/versioned arrays, guild settings | — | partial | Rows met with verification | subset of G 4.6 (46 open), N 5.1 |
| B3 | Inbox constants and limits | — | todo | Rows met | N 5.8 (23 open) |
| B4 | What the inbox store keeps (hosted serves from cache, so anything dropped is lost to hosted callers) | — | todo | Rows met; native and DO fixtures agree | M 1n (11 open) |
| B5 | Reading fidelity: attachments, embeds, reactions, pins and search wrappers | — | todo | Rows met | M 1e, 1f, 1i, 1k (68 open) |
| B6 | Wire existing REST reads into MCP tools on native and hosted (34 refuted as "SDK-only") | — | todo | Rows re-met with a tool-level test | R (34 refuted) |
| B7 | Shared stdio/HTTP tool contract: defaults, limits, paging, errors, annotations | — | partial | Contract snapshots pass on both | T (68 open) |
| B8 | Account and session lifecycle defects | — | partial | Rows met | A (38 open) |
| B9 | Gateway connection, close codes, heartbeat | — | partial | Rows met | G 4.1, 4.3 (18 open) |

## P4: activity and webhooks (BUILD package 6, delivery order 4)

| ID | Task | Depends | Status | Exit check | Pointers |
|---|---|---|---|---|---|
| X1 | Observed activity derived from committed events; event gap stays visible after a later page restores messages | H3 | partial (module, not wired) | Activity journey | `cloudflare/src/activity.rs` |
| X2 | Outbound subscriptions: event + outbox entry committed together; async delivery, stable ID, retry and failure state; access rechecked before send; unsent deliveries cancelled on revocation | X1, H5 | partial (module, not wired) | Interrupted delivery retries with the same ID; revoked content never sent | `cloudflare/src/webhook.rs` |
| X3 | Inbound Discord application webhooks: dedicated route, signature verification, durable accept before ack, retry dedup; separate from Gateway coverage | — | todo | Signature and replay journeys | RUNTIME.md "Activity and webhooks" |
| X4 | Separate queue consumer when fan-out or retry load needs it | X2 | todo (only if measured need) | Load measurement recorded | Cloudflare Queues |

## P5: hosted activation (delivery order 5)

| ID | Task | Depends | Status | Exit check |
|---|---|---|---|---|
| D1 | Deploy one isolated hosted account (owner-approved Cloudflare account and secrets) | H0–H7 | blocked: owner approval and credentials | Worker reachable over authenticated HTTP MCP |
| D2 | Measure: cold time to first usable rows, warm read and history-miss p50/p95, Discord calls, SQL rows and bytes, RPC count, reconnect outcomes, DO active duration, duty cycle | D1 | todo | Measurements recorded in `docs/target/evidence/` |
| D3 | Demonstrate migration and rollback on the deployed object | D1, H6 | todo | Recorded run |
| D4 | Placement: first-request placement measured before any location hint | D2 | todo | Recorded decision |

## P6: proof on Pantheon (BUILD package 7, delivery order 6)

| ID | Task | Depends | Status | Exit check |
|---|---|---|---|---|
| E1 | Owner setup: counterpart bot invited to Pantheon, dedicated test user account | — | blocked: owner | Tokens available to the run, never in the repo |
| E2 | `discord-e2e` entry point: `setup`, `run`, `report` (modules exist; `main.rs` is a placeholder) | — | todo | `discord-e2e setup` pins Pantheon IDs |
| E3 | V1–V4 natively | E1, E2 | todo | Evidence file cited in the register |
| E4 | Per-family scenarios as families land, native and hosted | E3, D1 | todo | Every `live-required` row PASS or disposition |
| E5 | Hosted run against Pantheon with order-5 measures | E4, D2 | todo | Evidence file |

## Side tracks

| ID | Task | Status | Note |
|---|---|---|---|
| W1 | Explicit writes by capability group, native first; hosted stays read-only; confirmed vs ambiguous outcomes; duplicate prevention | todo | W1–W94 (94 open); separate product decision |
| NET1 | Default hosted path (HTTPS in, REST and Gateway out of the object) proven against real Cloudflare and a real credential | todo | Part of D1 |
| NET2 | Private ingress (`tailnet-do` or Workers VPC over Tunnel), controlled egress proxy (fails closed), native runner on Hyperion or a Container with writer-fenced batches | todo (only if required) | 2026-11-27 Tailscale check: no exit node or subnet route |
| T1 | Breadth tail: remaining dispatches (most of G 4.5), send opcodes and IDENTIFY fields (G 4.2; review against identity-layer exclusions), capability bits (G 4.8), components, polls, stickers, rendering, truncation, rare REST reads | todo | After P2–P5 |
| O1 | Reuse the orchestration design from the `codex-lane-orchestrator` skill (research models first; top-tier model for critical verification) | ready | Lanes come from this file |

## Log

| Date | Change |
|---|---|
| 2026-11-28 | Tracker created. Snapshot recorded. Entry point set to H0 after finding that the hosted core (fencing, checkpoint, jobs, migrations) exists in part but has never been run against delivery order 2's exit checks. |
