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

## Working rules

- **Slice first, then widen.** One thin vertical slice (below) runs through
  every phase before any phase is widened. Phases keep their order inside the
  slice (A, then B, then C), but a phase is only "done enough for the slice"
  until the slice is green. After that, each widening round is picked from a
  measured gap and closes on one measurable exit (journey count, a latency or
  call-count number, a Pantheon pass). Work that moves no slice exit waits.
- **Confirm the path is live before changing it** (call sites, routing, a
  journey that exercises it). See the 2026-11-28 correction in the log.
- **Single agent, end to end.** One builder works the phases in order. No
  parallel lanes and no concurrent compiles: one `cargo` invocation at a time,
  at low priority, reusing the warm workspace `target/`. Read-only research may
  fan out; builds and edits do not.
- This file is edited in place as work lands: tasks are added, merged,
  condensed or dropped with a reason; finished detail is condensed into the log.

## The slice (current focus)

Feature: **a warm inbox read, hosted**. One account's `AccountInbox` syncs,
sleeps, wakes, resumes and serves a verified inbox with zero Discord calls, then
does it deployed and then against Pantheon. Each step touches one phase, about
the stated share of it, and exits on one check.

| ID | Step | Phase share | Depends | Status | Exit check |
|---|---|---|---|---|---|
| S1 | Phase A: A1–A12 done (A12 was already in the tree when the replan landed) | A ≈ 90% | — | done | gate PASS; tests 178 + 15; journeys 4/6 (`e929b7d`) |
| S2 | Decision memo `docs/target/HOSTS.md` answering only Q1, Q3, Q6, Q12; Q2, Q4, Q5, Q7–Q11, Q13 listed as open | B ≈ 30% | S1 | done | Memo committed; each answer names the C1 task it constrains |
| S3 | H0 baseline, then restart (H3/H4: Resume from the checkpoint, not Identify) and eviction (H7/H8: warm read, 0 upstream calls, no `syncing`) | C1 ≈ 40% | S2 | done | Journeys 6/6; H0 fact table filled |
| S4 | Deploy one isolated account (D1) and record cold time to first rows, warm p50, Discord calls per read (D2 subset) | C4 ≈ 20% | S3 | blocked: owner Cloudflare approval and secrets | Numbers in `docs/target/evidence/` |
| S5 | Pantheon V1 only (a DM updates unread and mentions), native then hosted (E1, E2, E3 subset) | C5 ≈ 10% | S4 | blocked: owner bot and test account | V1 evidence file, native and hosted |

**Not before the slice is green:** A12 and other "one engine" polish (the
activity/outbox move waits for C3); the full HOSTS.md (Q1–Q13); C2 breadth,
register rows, message-data and dispatch families; C3 webhooks; writes (W) and
private networking (NET); parallel lanes or concurrent compiles.

**After the slice:** rest of C1 (H1, H2, H5, H6, H9–H11), C2 access and READY
subsets (B1, B2), C3 (X1, X2), D2–D4, E3–E5, then the remaining HOSTS.md
questions, each as a measured gap.

## Critical path

```text
Slice    S1 ▶ S2 ▶ S3 ▶ S4 ▶ S5   (thin: one feature through every phase)       ◀ CURRENT: S4 (needs owner Cloudflare approval); unblocked meanwhile: H5 duplicate-alarm journey (the last H0 MISSING check)
Phase A  crate infrastructure: discord-client as a host-agnostic engine        (slice level done)
          platform adapters (REST, Gateway socket, clock, SQLite, scheduling, secrets),
          portable sync engine, one MCP contract, Worker duplication removed
Phase B  runtime design: hosted instance (Worker + AccountInbox) and
          local headless instance (native long-lived process), same engine
Phase C  end goal: hosted service
          C1 core (H0–H11) ─┬─ C2 service breadth (B1–B9)
                            ├─ C3 activity + webhooks (X1–X4)
                            └─ C4 activation + measurement (D1–D4)
                                 └─ C5 Pantheon proof (E1–E5)
side tracks: writes (W), private networking (NET), breadth tail
```

## Phase A: crate infrastructure

Goal: `discord-client` is a host-agnostic engine. A native headless process and
the `AccountInbox` Durable Object both drive it through platform adapters, and
the Worker no longer reimplements Discord logic.

State at start (read-only recon, `main` 0c78932):

| Concern | Portable seam | Native | Worker | Status |
|---|---|---|---|---|
| SQLite | `inbox/sql.rs` `Db`, `Backend` | `NativeDb` (WAL, exclusive lock) | `DoDb`/`DoTx` | present |
| Sync engine (reducer, store, tracker, reads) | generic over `Backend` + `read::Host` | `Discord` implements `Host` | `Account` implements `Host` | present; lifecycle around it duplicated |
| REST | only `read::Host::fetch` (one GET) | `transport/` + `api/rest/*`, native-gated | `cloudflare/src/discord.rs` reimplements 10 ops, query builders, search bound, 429 | partial, duplicated |
| Gateway socket | private `GatewaySocket` (`gateway/mod.rs:475`); shared `protocol.rs` pieces | `Connection<S>` + supervisor | two loops (`inbox.rs:666-804`, `unread.rs:44-150`); Identify written 3 times | partial, duplicated |
| Clock | `Host::now_ms` only | `SystemTime` | `Date::now` | partial |
| Scheduling / wake | job deadlines only | `hub.rs` notify + sleep | DO alarm policy (window, recovery, re-arm) | absent as a seam |
| Secrets | none | keyring, `DISCORD_TOKEN`, change observer | `env.secret`; rotation unseen on a live isolate | absent as a seam |
| MCP contract | `contract.rs` (names, schemas, annotations, `prepare`) | rmcp handlers | hand-rolled `protocol.rs`/`modern.rs`; 12 read handlers written twice; outputs diverge | partial |

Unwired: `activity.rs`, `webhook.rs` (no callers), `AccountReads` (bound, never
addressed). Worker journeys 3/6 PASS on 2026-11-27 (restart, eviction, protocol fail).

| ID | Task | Depends | Status | Exit check |
|---|---|---|---|---|
| A1 | Wasm compile gate for the portable half, plus `scripts/gate` (wasm, native, worker, boundaries; one step at a time; installs pinned boundary tools if missing) | — | done | `scripts/gate` PASS and `scripts/gate test` 152/152 on 2026-11-28 |
| A2 | Pure Discord helpers portable. Done: one `snowflake::search_bound` for native REST, inbox search (fixes T51), MCP server and Worker (`e74019b`); one `gateway_protocol::identify_payload` + `CAPABILITIES` for native and both Worker loops, byte-exact test. Query builders and 429/retry-after handling move with the REST port in A5 | A1 | done | `scripts/gate` PASS; tests 154/154 + 13/13 |
| A3 | Platform port traits in `discord-client/src/platform/` (portable): `Http` (`Request` → `Raw`), `GatewayConnector` + `GatewaySocket` (`Frame`), `Clock`, `Scheduler` (one pending wake, earliest wins), `CredentialSource` (token + digest, redacted debug), bundled by `Platform`. `read::Host` is re-derived from them in A9 | A2 | done | wasm + native gate PASS; fake-port test; tests 155/155 |
| A4 | Native adapters in `platform/native.rs`: `Http` for `Discord` (over `call_once`), `NativeGateway`/`NativeSocket` (wreq frames ↔ `Frame`), `SystemClock`, `WakeSlot` (earliest wins, fires once), `CredentialSource` for `Credentials`; one portable `token_digest` now used by the Worker too | A3 | done | gate PASS; tests 158/158 (frame round trip, wake slot, clock) |
| A5 | REST surface portable: `Rest<'a, H: Http>`; typed read endpoints, `Query`, query builders, `ReadObject`, `RestError` and 429/202 parsing build without `native` and are exported as `discord_client::rest`; native credential/online/rejection handling is Discord's `Http` impl; writes, uploads and inbox ops stay native | A4 | done | gate PASS (wasm + native + worker + boundaries); tests 159/159 incl. typed read, 429 and 202 over a fake `Http` (`8fde9b8`, `edfb360`) |
| A6 | Portable Gateway driver: sans-IO `gateway_driver::Driver` owns HELLO, IDENTIFY/RESUME (`handshake`), heartbeat timing and expiry, ACK, server beat requests, RECONNECT, INVALID_SESSION backoff (+ `Disconnected`, `InvalidateCheckpoint`), dispatch validation and handshake timeout. All three hosts run on it: native `Connection::run` (`on_packet` for JSON/ETF, `after_hello`), Worker `AccountInbox` and the unread snapshot. Hosts keep only watchers, member-request budget, decoding and dispatch | A4 | done | gate PASS; tests 168/168 incl. native overdue-beat, resume-replay, missing-ACK, invalid-session tests; Worker journeys 3/6 (unchanged baseline) |
| A7 | Portable wake policy `inbox::wake`: `Policy::{ON_DEMAND, ALWAYS_ON}`, `next_wake`, `idle`, `reuse_armed`, `persist_last_request` (pure). Worker `ensure_wake`/`idle` and native preload wait both use it; Worker's private wake enum and window constants removed | A3 | done | gate PASS; tests 176/176 incl. duplicate wake, missing alarm after eviction, idle stop, overdue job, terminal, always-on; journeys 3/6 (baseline) |
| A8 | Credential lifecycle: portable `platform::CredentialWatch` (first, unchanged, rotated, missing by digest); the Worker observes the secret on every request and rebuilds its account on rotation, so the new account's `claim_writer` fences the old one's late writes. Native keeps its existing observer (keychain/env change fences the gateway; covered by `credentials` tests) | A3 | done | gate PASS; tests 178/178 incl. watch transitions and store rotation (generations bump, resume wiped, late page rejected); journeys 3/6 |
| A9 | Engine facade `discord_client::engine::Runtime`: a host supplies its `Platform`, tracker view, preloaded marker and optional cached guild; a blanket `impl Host for R: Runtime` writes the inbox host once (clock, secure randomness via `Clock::fill_random`, `fetch` over `Http`, `guild_of`, background pause). `Discord` implements `Platform` (its REST, Gateway connector, system clock, wake slot, credential) and `Runtime`; its hand-written `Host` impl is gone. The Worker moves onto `Runtime` in A10 | A5–A8 | done | gate PASS (no module cycle); tests 178/178 + 13/13 |
| A10 | Worker platform (`cloudflare/src/platform.rs`): `WorkerClock` (Date, Delay, crypto), `DoAlarm` scheduler, `WorkerSocket` (event pump into a channel, no self-borrow) and `GatewayConnector` for `DiscordNetwork`. `Account` implements `Http` (read-only GET), `CredentialSource`, `Platform` and `engine::Runtime`; its hand-written `Host` is gone; the inbox gateway loop runs on the ports. `Scheduler` is now async (DO alarms are). Moved on: the Worker REST tool layer and the 429 string match go with A11; restart/eviction failures are C1 (H3/H4, H7/H8) | A9 | done | gate PASS; tests 178/178; journeys 3/6 (no regression) |
| A11 | One tool dispatch for both surfaces: every hosted read runs from `discord_mcp_server::reads` (12 tools; `find_user_without_session` for hosts without a live Gateway) over `rest::Rest<H: Http>`, used by the native rmcp handlers (adding only live mention naming and the Gateway member search) and by the Worker's live path `params::read` (structured errors via `ToolFailure::from_error`); hosted `unread` runs on the shared driver and reducer. Version negotiation and JSON-RPC -32602 fixed (journey `protocol` PASS). Contract parity test over all shared reads (fixed `pinned_at` and `context` schemas); search now returns hit context on both surfaces; hosted `get_message` returns the model. Worker read code 1,049 → 454 lines | A10 | done | gate PASS; tests 178 + 15; journeys 4/6 |
| A12 | Layering cleanup: activity and outbox store into `discord-client` (portable SQL) for both hosts; remove or schedule `AccountReads`; remove the `DISCORD_ACCOUNT_ID`-implies-inbox ambiguity (`cloudflare/src/lib.rs:46`) | A9 | done | `inbox::activity` now lives in `discord-client` (portable SQL; webhooks import it); `AccountReads` reduced to a 410 stub, its `deleted_classes` migration is a D1 deploy step; the unread route uses only `INBOX_ENABLED`; gate PASS (deslop clean); tests 180 + 15; journeys 4/6 |

Phase A is done.

## Phase B: runtime design (hosted and local headless)

Deliverable: `docs/target/HOSTS.md`, the host design for (1) the hosted
instance, Worker + `AccountInbox`, and (2) a local headless instance, a native
long-lived process serving MCP to many local clients, both over the Phase A
engine. RUNTIME.md stays the storage and sync design and links to it. Each
question below gets a decision, with its evidence and its exit check.

| ID | Question | Evidence |
|---|---|---|
| Q1 | Single writer across hosts: exclusive, or independent stores and Gateway sessions per host | `gateway/writer.rs:62-123`, `store/checkpoint.rs:18-52` |
| Q2 | Local store sharing: HTTP MCP listener on the headless process vs IPC read proxy; how `inbox` CLI reaches a running instance | `native_db.rs:26-35`, `local_inbox.rs:81-90` |
| Q3 | Headless lifecycle: `serve` mode, SIGTERM drain (Gateway shutdown, lease release), restart after halt, status surface, unit file | `src/main.rs:14-87`, `gateway/mod.rs:302-345` |
| Q4 | One HTTP MCP implementation for both HTTP hosts (rmcp streamable HTTP vs Worker dispatchers); `serverInfo` | `cloudflare/src/protocol.rs`, `modern.rs`; journey protocol FAIL |
| Q5 | MCP authentication: per-installation for hosted; loopback plus token for headless | `cloudflare/src/lib.rs:125-134` |
| Q6 | Installation and verified account resolution before addressing an object; multi-account | `cloudflare/src/lib.rs:69-78`, `inbox.rs:542-547` |
| Q7 | Secrets per host, rotation signal, alert on a rejected token | `credentials.rs:48-152`, `inbox.rs:259-263` |
| Q8 | Halt semantics: which failures persist durably on each host | `gateway/mod.rs:302-310`, `inbox.rs:304-316` |
| Q9 | Rate-limit budget: per-route buckets, foreground-first, always-on vs on-demand cost | `store/jobs.rs:67-81,186-199` |
| Q10 | Activity and webhooks as a crate concern; single wake; inbound application events on hosted | `webhook.rs:27-141`, `activity.rs:159-269` |
| Q11 | Write surface per host; reply journal across many clients | `contract.rs:613-630`, `store/replies.rs:30-60` |
| Q12 | Sync policy per host (always-on vs on-demand), idle window, p50/p95 instrumentation | `inbox.rs:41,420-425`; journey eviction FAIL |
| Q13 | Evidence paths per host (`docs/target/evidence/` does not exist yet) | BUILD.md delivery order 5–6 |

**Phase B is done (2026-11-28).** HOSTS.md decides all of Q1–Q13, each with
evidence, the tasks it constrains and an exit check. Phase C's new tasks from
those decisions: H12–H14 below (Q7, Q8, Q9) and C6, the local headless
instance (Q2–Q5, Q11).

## Phase C entry point

**H0, the hosted slice baseline** (first C task, step S3, once S2 is done).
Run delivery order 2's exit checks against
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

## C1: hosted account service core (BUILD package 6, delivery order 2)

| ID | Task | Depends | Status | Exit check | Pointers |
|---|---|---|---|---|---|
| H0 | Baseline: run order-2 exit checks on `AccountInbox`, record PASS/FAIL/MISSING per check | — | done | Fact table (journeys 6/6 on `main`, 2026-11-28): old DB opens after migration: PASS (`migration`: populated schema-1 DO store → 22, rows kept; `rollback`: older reader refuses newer schema); duplicate events: PASS (restart replays seq 3 = 501 once); duplicate alarm: PASS (`alarm` journey); crash before commit repeats work: PASS (restart retries the held history page); crash after commit resumes after it: PASS (Resume at seq 2); verified warm reads make zero Discord calls while a backfill is queued: PASS (`warm-read`: 20 reads, p50 5 ms, p95 9 ms, 0 upstream) | `cloudflare/emulation/journeys`, `cloudflare/src/inbox.rs` |
| H1 | Account object identity: installation + **verified** account ID; reject a credential whose account differs from `DISCORD_ACCOUNT_ID` | H0 | done | `account-mismatch` journey PASS: a credential whose READY names account 1, under `DISCORD_ACCOUNT_ID` 2, is refused with `account_mismatch` and no rows; the halt persists (H12); key `inbox:v1:{installation}:{account}` | `cloudflare/src/lib.rs` (object name), `store/checkpoint.rs` `claim_writer` |
| H2 | Generation fencing: credential, writer and access generations fence async writes, pending jobs and in-flight reads; credential change forces reverification | H1 | done | Store test `credential_rotation_bumps_generations_wipes_resume_and_rejects_late_pages` (late page after rotation discarded); `revoked-access` journey (access change hides cache, cursor and search hit) | `store/checkpoint.rs` `Fence`, `store/apply.rs:400`, `cloudflare/src/inbox.rs:307` |
| H3 | Durable sync checkpoint: session ID, validated resume URL, last committed sequence committed with all projection effects (also for no-op events); a failed write or gap cannot advance it | H2 | done | `restart` journey: crash before commit retries the held page; crash after commit Resumes at the committed sequence 2 with no duplicate rows | `gateway/protocol.rs` (`resume_gateway_url`), `store/checkpoint.rs` |
| H4 | On-demand Resume, else new session, re-establish access, reconcile gaps; ten-minute idle window then close and mark resume uncertain | H3 | done | `restart` and `eviction` journeys Resume; `invalid-session` journey: Resume refused with op 9, then Identify (6 → 2), inbox usable again; idle close after the 10-minute window via `inbox::wake` | `cloudflare/src/inbox.rs` gateway task |
| H5 | Durable job table + one alarm: kinds (recovery, backfill, delivery), scope, cursor, priority, next attempt, lease; coalesce identical demand; persist rate-limit deadlines; bounded work per wake, re-arm; duplicate alarm harmless; recovery wake kept armed | H3 | done | `alarm` journey (duplicate alarms harmless); job kinds preload, repair and activity delivery all on the one alarm (`job_deadline` = min of job and delivery deadlines); persisted cooldowns (H13) | `store/jobs.rs`, `store/jobs/repair.rs`, `cloudflare/src/inbox.rs:219` |
| H6 | App-level additive migrations on both backends; populated old store opens; interrupted upgrade; older reader facing newer schema refuses safely | H0 | done | DO: `migration` (populated schema-1 store → latest, rows kept), `interrupted-upgrade` (a V2 statement failing partway leaves schema 1, no partial table, all rows, reads refused; next start completes), `rollback` (older reader refuses a newer schema); native: `populated_v1_migrates_after_an_interrupted_upgrade` | `store/migrate.rs`, `native_db.rs`, `activity.rs:159` |
| H7 | Warm read path: one Worker→object request, batched indexed SQL in one transaction, no per-row lookups, zero Discord calls; durable last-request/alarm writes off the warm path | H5 | done | Warm inbox journey asserts 0 upstream calls with a backfill queued | `inbox/read`, `cloudflare/src/inbox.rs` |
| H8 | Idle restart: `syncing`/`stale` when access evidence is missing, protected fields withheld while verifying, then serve cache without refetching known history | H4, H7 | done | `eviction` journey PASS: first read 22 ms, stale, rows withheld; first usable rows 73 ms after Resume; only upstream call is the Gateway upgrade | RUNTIME.md "Fast read path" |
| H9 | History miss and search: one shared page fetch per need, background coverage extension, upstream search while coverage is partial; decide FTS5 from query plans | H5 | done (FTS5: decide from S4 data) | `shared-miss` journey PASS: 5 concurrent misses beside an in-flight preload make no extra call (1 upstream in total, same page for all); misses fetch the shared 25-message page and return the caller's `limit`, so a cursor's next page is usually already cached (`history_fetches_recent_first_then_resumes_from_cache_and_cursor`); upstream search stays while coverage is partial; FTS5 waits for representative data and query plans from the deployed account (S4) | `inbox/coverage.rs` |
| H10 | Scope denial on legacy `AccountReads` cache before the hosted inbox is exposed; keep `ACCOUNT_READS` during transition | H2 | done | `AccountReads` is a 410 stub and no route reaches it (A12), so no legacy cache can serve a revoked scope; its `deleted_classes` migration is a D1 step | `cloudflare/src/cache.rs` |
| H11 | Restore path: after point-in-time restore, reverify access and reconcile external sends before delivery resumes | H6, X2 | done (emulated) | `restore` journey: the object database is put back to a snapshot taken while a delivery was queued; after the restore, reads are withheld until a Resume verifies the session, and the queued event is re-sent under its original ID (receivers dedupe by ID); one ID per created message. Found and fixed: activity IDs used a constant stream with per-session sequence numbers, so a new session's message could collide with an old ID (silently dropped) and a replayed message got a new ID; message events are now keyed by the message, updates and gaps by a session-scoped stream. Real PITR belongs to D1 | RUNTIME.md "Database and recovery" |
| H12 | Persisted halts (HOSTS Q8): rejected credential, Gateway cooldown with `retry_at`, account mismatch stored in `meta` on both backends; an alarm or restart never retries them; replace the `HTTP 429` string match in `run_gateway` with typed checks | H4 | done (hosted); native: credential rejection already durable, cooldown in memory by design (HOSTS Q8) | `rejected` journey PASS: after a 4004 close and an eviction, reads still refused and 0 upstream calls; store test `halts_persist_until_their_condition_clears`; typed `platform::RateLimited` replaces the `HTTP 429` string match | `cloudflare/src/inbox.rs:676-685`, `gateway/mod.rs:302-345` |
| H13 | Rate-limit budget (HOSTS Q9): per-bucket tracking, background 429 persists `next_attempt` on the job, global 429 pauses background work, foreground returns the typed error | H5 | done | `rate-limit` journey PASS: a background 429 held work 3.3 s for `retry_after` 3 s, 10 reads and the alarms meanwhile made 0 calls, then the page was retried; fixed: a throttled job was deleted instead of re-queued (store test `throttled_job_stays_queued_until_its_cooldown`) | `store/jobs.rs`, `api/rest/mod.rs` |
| H14 | Rejected-token signal (HOSTS Q7): `credential_rejected` in every tool response, stable-code `console_error` on hosted, delivery event when a destination exists | H12 | done (hosted) | `rejected` journey PASS: every read after a 4004, including after eviction, fails with `credential_rejected: Discord closed the gateway (4004)`; each halt logs one JSON line `{"event":"inbox_halt",...}` for Workers Logs alerts; delivery event waits for C3; native already reports its rejected login | `credentials.rs`, `cloudflare/src/inbox.rs` |

## C2: breadth the service depends on (BUILD packages 1–4)

Critical subsets only; the rest is in the breadth tail below.

| ID | Task | Depends | Status | Exit check | Register |
|---|---|---|---|---|---|
| B1 | Access-affecting dispatches: permission loss, channel/thread delete, role change, member removal, guild leave purge history, search, previews and pending responses | H2 | done | Hosted: `revoked-access` and `activity-revoked` journeys. Engine (shared by native and hosted): reducer tests for permission overwrite loss, `GUILD_UPDATE` role inventory, `GUILD_MEMBER_UPDATE`/`REMOVE`, `GUILD_DELETE`, `CHANNEL_DELETE`, and new `GUILD_ROLE_DELETE`, `GUILD_ROLE_UPDATE`, `THREAD_DELETE` tests; store `revocation_purges_and_fences_pages` (purges history, previews, jobs and now unsent activity); read tests drop revoked rows from pages and search | subset of G137–G443 (4.5), N 5.5 |
| B2 | READY data the inbox needs: read states, partial/versioned arrays, guild settings | — | partial | Rows met with verification | subset of G 4.6 (46 open), N 5.1 |
| B3 | Inbox constants and limits | — | todo | Rows met | N 5.8 (23 open) |
| B4 | What the inbox store keeps (hosted serves from cache, so anything dropped is lost to hosted callers) | — | todo | Rows met; native and DO fixtures agree | M 1n (11 open) |
| B5 | Reading fidelity: attachments, embeds, reactions, pins and search wrappers | — | todo | Rows met | M 1e, 1f, 1i, 1k (68 open) |
| B6 | Wire existing REST reads into MCP tools on native and hosted (34 refuted as "SDK-only") | — | todo | Rows re-met with a tool-level test | R (34 refuted) |
| B7 | Shared stdio/HTTP tool contract: defaults, limits, paging, errors, annotations | — | partial | Contract snapshots pass on both | T (68 open) |
| B8 | Account and session lifecycle defects | — | partial | Rows met | A (38 open) |
| B9 | Gateway connection, close codes, heartbeat | — | partial | Rows met | G 4.1, 4.3 (18 open) |

## C3: activity and webhooks (BUILD package 6, delivery order 4)

| ID | Task | Depends | Status | Exit check | Pointers |
|---|---|---|---|---|---|
| X1 | Observed activity derived from committed events; event gap stays visible after a later page restores messages | H3 | done (hosted) | Activity events derived per dispatch (`Event::from_dispatch`) and recorded by `Op::Observed` inside the dispatch transaction, only for channels with live history access; tables created by the store migration; `activity` journey | `cloudflare/src/activity.rs` |
| X2 | Outbound subscriptions: event + outbox entry committed together; async delivery, stable ID, retry and failure state; access rechecked before send; unsent deliveries cancelled on revocation | X1, H5 | done (hosted) | `activity` journey PASS: event for message 501 failed once (500) and was delivered with the same event ID, bearer attached, no content; `activity-revoked` PASS: losing history access deletes the channel's queued deliveries in the same transaction (`purge` → `revoke_scope`), none sent afterwards; delivery runs from the one alarm and its deadline joins `job_deadline` | `cloudflare/src/webhook.rs` |
| X3 | Inbound Discord application webhooks: dedicated route, signature verification, durable accept before ack, retry dedup; separate from Gateway coverage | — | out of scope (HOSTS Q10: the hosted surface reads a user account; it has no Discord application to receive events for) | Signature and replay journeys | RUNTIME.md "Activity and webhooks" |
| X4 | Separate queue consumer when fan-out or retry load needs it | X2 | todo (only if measured need) | Load measurement recorded | Cloudflare Queues |

## C4: hosted activation (delivery order 5)

| ID | Task | Depends | Status | Exit check |
|---|---|---|---|---|
| D1 | Deploy one isolated hosted account (owner-approved Cloudflare account and secrets) | H0–H7 | rolled back 2026-11-28: Worker and secrets deleted at the owner's request | Worker reachable over authenticated HTTP MCP |
| D2 | Measure: cold time to first usable rows, warm read and history-miss p50/p95, Discord calls, SQL rows and bytes, RPC count, reconnect outcomes, DO active duration, duty cycle | D1 | todo | Measurements recorded in `docs/target/evidence/` |
| D3 | Demonstrate migration and rollback on the deployed object | D1, H6 | todo | Recorded run |
| D4 | Placement: first-request placement measured before any location hint | D2 | todo | Recorded decision |

## C5: proof on Pantheon (BUILD package 7, delivery order 6)

| ID | Task | Depends | Status | Exit check |
|---|---|---|---|---|
| E1 | Owner setup: counterpart bot invited to Pantheon, dedicated test user account | — | blocked: owner | Tokens available to the run, never in the repo |
| E2 | `discord-e2e` entry point: `setup`, `run`, `report` (modules exist; `main.rs` is a placeholder) | — | todo | `discord-e2e setup` pins Pantheon IDs |
| E3 | V1–V4 natively | E1, E2 | todo | Evidence file cited in the register |
| E4 | Per-family scenarios as families land, native and hosted | E3, D1 | todo | Every `live-required` row PASS or disposition |
| E5 | Hosted run against Pantheon with order-5 measures | E4, D2 | todo | Evidence file |

## C6: local headless instance (HOSTS Q2–Q5, Q11)

| ID | Task | Depends | Status | Exit check | Pointers |
|---|---|---|---|---|---|
| L1 | `discord-mcp serve`: one `ALWAYS_ON` process holding the writer lease, rmcp streamable HTTP on `127.0.0.1` with a 0600 bearer token file and an `Origin` check; non-loopback bind refused | Phase A | done | `discord-mcp serve` (`src/serve.rs`): rmcp streamable HTTP on `127.0.0.1` only, `DISCORD_MCP_SERVE_PORT` (default 8765), constant-time bearer from a 0600 `serve.token`, loopback-only `Origin`; evidence `evidence/headless/2026-11-28-serve-smoke.md` (401, 401, 403, 404, initialize, port refusal) | `src/main.rs`, HOSTS Q2/Q4/Q5 |
| L2 | Drain on SIGTERM/SIGINT: stop accepting, 5 s in-flight bound, close the Gateway with a resumable code, flush checkpoint, drop the lease | L1 | done | `shutdown_closes_resumably_and_going_offline_does_not` drives the run loop: offline closes 1000, process shutdown 4000; resume from the saved checkpoint is `socket_resumes_replays_and_detects_a_missing_ack` (sends op 6 with the saved sequence); `serve` exits about 600 ms after SIGTERM. Fixed: the run loop's offline path still closed with 1000 during a shutdown | HOSTS Q3, `gateway/mod.rs` |
| L3 | `inbox` CLI beside a running instance: `info` and `export` read through WAL without the lease, `delete` refused while running | L1 | done | Unit test `export_and_delete_only_the_selected_idle_account` (live writer: inspect and export succeed, delete refused); HOSTS Q2 updated from listener calls to WAL readers | `session/local_inbox.rs`, HOSTS Q2 |
| L4 | Transport-neutral protocol script run against the Worker and `serve`; `serverInfo.title` names the host | L1 | done | `parity` journey PASS (16 shared tools identical); `serverInfo.name` is `discord-mcp` on both hosts, `title` `discord-mcp (local)` or `discord-mcp (hosted)` (the hosted name was `discord-mcp-cloudflare`) | `cloudflare/emulation/journeys/protocol.ts`, HOSTS Q4 |
| L5 | launchd plist and systemd user unit with restart delay ≥ `DISCORD_MCP_GATEWAY_MAX_BACKOFF_SECS` | L2 | partial | Units in `contrib/headless/` (systemd `Restart=on-failure`, `RestartSec=60`; launchd `KeepAlive` on failure, `ThrottleInterval` 60); plist passes `plutil -lint`; a kill-and-restart run was not done because it installs an agent on the owner's machine | HOSTS Q3 |
| L6 | Reply journal across headless clients | L1 | done | `concurrent_clients_reserve_one_reply`: 8 concurrent clients on the one `serve` store reserve the same reply request once (one `New`, the rest see it); retries stay `ambiguous`, never re-sent (`replies_are_journaled_once_and_reconciled_by_echo`) | `store/replies.rs`, HOSTS Q11 |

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
| 2026-11-28 | **Hosted deploy rolled back.** With the owner's token on the deployed Worker, the account object opened ~5 Gateway sessions from Cloudflare IPs in ~20 s (Discord closed 4000; the immediate-reconnect backoff retried; then 4004). Locally the same build reached READY in ~4 s. The owner reported the account marked suspicious; the `DISCORD_TOKEN` secret and the `discord-mcp-reader` Worker were deleted. Finding (1) fixed the same day, not deployed: only a session that became healthy reconnects at once; after one Discord ended before READY/RESUMED, nothing starts another for 30 s; hard cap 3 sessions per 10 min (persisted cooldown halt). Journey `session-cap` reproduces the incident offline: 1 session in 8 s of requests every 300 ms. Finding (2): unready inbox pages now carry the last Gateway error. Hosted live checks only with a dedicated test account. |
| 2026-11-28 | Register counts corrected: the README's "No recorded gap"/"Open" columns did not count `met` rows (01 showed 3 met while 171 were). Recounted from rows and relabelled `Met`: 669 of 1,350 met, 681 open (Gateway 275, not 219). Message families 1e–1i: 73 rows re-closed — `MessageData` returns every Discord field unchanged in `details`, proven by `every_documented_media_field_reaches_callers`; the rows predated it. Behavioural rows (forwards, gateway reaction/poll events, display limits, pins without reactions) stay open. |
| 2026-11-28 | Register pass (Gateway): G15 binary frames (workerd Blob → zero bytes; fixed), G16, G18, G30, G35, G45, G46 (immediate backoff reconnect), G47, G48 (on-time resumable idle close) met; G17 route fixed, compression open. Unread snapshot now on the shared connector. Journeys 24/24; register open 1,127 → 1,118; Worker redeployed. Next: portable `Inflater` (move `gateway/compression.rs` and the JSON path of `encoding.rs` out of the native gate; `flate2`'s miniz backend builds for wasm) so the Worker can use zlib-stream (G14, G17, G8), plus a streaming-deflate fixture. |
| 2026-11-28 | D1 deploy approved by the owner. `AccountReads` deleted (migration v3; nothing was deployed before, so no data existed). Deployed `discord-mcp-reader` to the owner's Cloudflare account with the inbox on for one account; `MCP_ACCESS_TOKEN` set from a 0600 file in the app data dir; unauthenticated `/mcp` returns 401. The owner sets `DISCORD_TOKEN` from the keychain; then S4 measures. E1: `~/hub/kb-mcp/.env` holds only Cloudflare credentials, no Discord test bot or account. |
| 2026-11-28 | H6 and H11 done (emulated), L2, L3, L4, L6 done. Activity ID bug fixed (sequence restarts per session made IDs collide or change). Journeys 19/19; tests 185 + 15. |
| 2026-11-28 | C3 X1/X2 done on hosted: activity is recorded with its dispatch and delivered from the single alarm with a send-time access recheck; revocation deletes unsent deliveries in its own transaction; fixture route may use a loopback http receiver. H5 done. Journeys 17/17. |
| 2026-11-28 | H1–H4 done, H9 partial: new `account-mismatch`, `invalid-session` and `shared-miss` journeys; fixture can refuse Resume. Journeys 15/15. |
| 2026-11-28 | L1 done: `discord-mcp serve`, the local headless instance, serves MCP over loopback streamable HTTP with a bearer token file and an Origin check; a process shutdown now ends the Gateway session resumably (4000), going offline or a halt still uses 1000. L2 partial. |
| 2026-11-28 | H13 done and H5 duplicate-alarm check PASS. Bug found by the new `rate-limit` journey: `finish_job` deleted a throttled preload job, so a 429 lost that channel's backfill on both hosts; it now stays queued, due at the cooldown. Fixture-route-only `INBOX_TEST_RECOVERY_MS` makes alarms observable. Journeys 11/11; tests 182 + 15. |
| 2026-11-28 | H12 done (hosted): schema 23 `halt` table; `Store::persist_halt`/`active_halt` (cleared by a new credential digest, cooldowns lapse); the account object persists credential, account-mismatch and cooldown halts, restores them on activation, and arms its alarm for a cooldown's end; the upgrade's 429 is a typed `platform::RateLimited`. New `rejected` journey; journeys 9/9; tests 181 + 15. |
| 2026-11-28 | Phase B done: HOSTS.md now decides Q2, Q4, Q5, Q7–Q11 and Q13 as well (headless store sharing through its own listener, rmcp HTTP natively plus a shared protocol script, loopback bearer auth, rejected-token signal, persisted halts, per-bucket rate limits with persisted job deadlines, delivery as one more job kind on the single alarm, read-only hosted surface, evidence paths). New tasks: H12–H14, C6 (L1–L6). First evidence file: `evidence/hosted-fixture/2026-11-28-journeys.md`. |
| 2026-11-28 | New `migration` journey: the object's real DO database rebuilt offline as a populated schema-1 store migrates to schema 22, keeps its rows and serves a verified inbox. Journeys 8/8. |
| 2026-11-28 | H7 done: new `warm-read` journey, 20 inbox reads with the history backfill held in flight make 0 upstream calls (p50 5 ms, p95 9 ms locally). Journeys 7/7. |
| 2026-11-28 | S3 done, journeys 6/6. Restart: the fixture advertised a `ws://127.0.0.1` resume URL, which `gateway_origin` correctly refuses, so no checkpoint was ever saved; the fixture now advertises a real-shaped origin (the fixture route already dials itself). Eviction: the journey demanded rows with zero calls right after eviction, contradicting RUNTIME fast-read 2 (withhold until the session is verified, then serve cache without refetch); it now checks that rule and passes. HOSTS.md Q6 corrected the same way. H0 fact table filled; H8 and H10 done. |
| 2026-11-28 | S2 done: `HOSTS.md` decides Q1 (independent stores, one writer per account per host), Q3 (headless `serve`, drain with a resumable close, hosted checkpoint durable at ack), Q6 (key by installation and configured account; a verified credential digest serves warm reads with 0 upstream calls, which is the H7/H8 fix) and Q12 (on-demand hosted, always-on native, S4 numbers before tuning). A12 also landed (`5615fcc`). Next: S3. |
| 2026-11-28 | Replanned as a thin vertical slice (S1–S5): one feature, the warm hosted inbox read, goes through every phase before any phase widens. Phase B shrinks to a Q1/Q3/Q6/Q12 memo for the slice; A12 is deferred. Reason: strict phase order left B and C at 0% while A11 kept growing, and nothing proved the hosted service end to end. |
| 2026-11-28 | Correction: commits 98d31d5–65bf708 first switched `cloudflare/src/discord.rs::read`, which only serves the `discord_unread` snapshot fallback; the live hosted read path is `cloudflare/src/params.rs::read`. The live path now runs on the shared reads, and the dead duplicates in `discord.rs` are deleted. |
| 2026-11-28 | A11 slice: hosted MCP negotiates any supported requested version (2026-07-28 included) and reports unknown tools and invalid arguments as JSON-RPC -32602 on both the legacy and modern dispatchers; journey `protocol` now PASS, journeys 4/6. |
| 2026-11-28 | Worker journeys had silently dropped to 0/6 after the d4 lane required `DISCORD_NETWORK_ROUTE=fixture` for endpoint overrides; the journey harness now selects it. Baseline restored to 3/6 (restart: Identify instead of Resume → C1 H3/H4; eviction: syncing + 2 upstream calls → C1 H7/H8; protocol: version negotiation and invalid params → A11). |
| 2026-11-28 | Phases A (crate infrastructure) and B (hosted and local headless design) inserted before the hosted service, per owner direction; single-agent, one-build-at-a-time rule. Phase A tasks A1–A12 and design questions Q1–Q13 from a read-only recon (7 subsystem readers + synthesis, evidence at path:line). |
| 2026-11-28 | Tracker created. Snapshot recorded. Entry point set to H0 after finding that the hosted core (fencing, checkpoint, jobs, migrations) exists in part but has never been run against delivery order 2's exit checks. |
