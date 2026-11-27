# Worker fixture journeys

Run from the repository root with Bun, Node/npm, and `worker-build` installed.

```sh
cloudflare/emulation/journeys/run.sh
cloudflare/emulation/journeys/run.sh restart eviction
```

The runner builds once with `worker-build --release --locked`, starts
`npx --yes wrangler@4.168.0 dev --local` on loopback, and prints a result for
each selected journey. A failed journey gives the run exit code 1. Each journey
gets a fresh temporary state directory, reused across that journey's restarts.
The proxy counts REST requests and Gateway upgrades from the Worker. Fixture
control and MCP client requests are outside that count.

## 2026-11-27 Asia/Kolkata

Harness commit `1374eb7eed9f9e60748ac71e90ebe4d8d86451cf`. Worker and shared
fixture baseline `20c22c7b47d6c3efc40bc9f1c13f2731b520de62`. Bun 1.4.3,
Node 26.13.1, and Wrangler 4.168.0. The release Worker build passed.
Journey durations include local process startup and cleanup.

| Journey | Result | Duration | Observation |
| --- | --- | ---: | --- |
| Cold start | PASS | 5,563 ms | First response at 39 ms withheld rows while READY was held. First usable response at 52 ms included two cached rows. |
| Restart | FAIL | 5,430 ms | Killed Wrangler with a history fetch held open after dispatch sequence 2 became visible. On restart the Worker sent Identify. Resume, replay deduplication, and queued history recovery could not be exercised. |
| Rollback | PASS | 4,664 ms | The older reader withheld all rows and reported a schema error. The synthetic schema 2 marker, added table, and existing message survived. |
| Eviction | FAIL | 8,471 ms | After recycling the runtime with the verified cache on disk, the first read took 17 ms and returned `syncing` with zero rows. The proxy saw two calls through 250 ms after the reply, a Gateway upgrade and a mentions fetch. |
| Protocol | FAIL | 1,293 ms | Initializing with 2026-07-28 negotiated 2025-11-25. Modern discovery, both supported legacy versions, the older headerless fallback, parity of all 15 tool definitions across request modes, and invalid-parameter checks passed. |
| Revoked access | PASS | 1,269 ms | A Gateway permission update hid the channel, cached history, old cursor, and cached search hit. The unaffected DM stayed readable. |

`JOURNEYS 3/6 PASS` in 26,699 ms after the Worker build.

Eviction uses a clean Wrangler recycle to discard in-memory Durable Object
state while preserving SQLite. Rollback applies a synthetic additive migration
offline to the populated local database. These results cover local fixtures
with synthetic account credentials. Hosted behavior and live Discord were
outside this run.

The TypeScript strict check and ShellCheck passed. Native `blaze-build check`
and `blaze-build` both stopped while opening the generated workspace's patched
`btls/Cargo.toml`, which was present through the cache symlink.

## Integration gate follow-up

The reported gate ran against the integration snapshot. The local lane HEAD
was `5c056c9`; comparison against main at `b4b9587` found the same Rust
sources at every reported Clippy location. This lane contributes only journey
files.

| Gate | Result | Owner evidence |
| --- | --- | --- |
| Native Clippy | FAIL (integration log) | `crates/discord-client/src/inbox/reduce.rs:1040` assigns `my_id` after `State::default()` in a test. |
| Worker Wasm Clippy | FAIL (reproduced) | 11 dead-code diagnostics in `cloudflare/src/params.rs`. Three `collapsible_if` diagnostics in `cloudflare/src/cache.rs:76`, `cloudflare/src/unread.rs:144`, and `cloudflare/src/lib.rs:112`. |
| Portable libraries Wasm Clippy | PASS | Both portable libraries passed with `--no-default-features --target wasm32-unknown-unknown --locked -- -D warnings`. |
| Worker Wasm release build | PASS | `worker-build --release --locked` built and optimized the Worker. |
| Architecture | PASS | `deslop-please --allow .deslop-please.allow` reported `ok`. The integration log lists this command without a cycle or field-leak diagnostic. |

A local rerun on the rebuilt Worker again reported `JOURNEYS 3/6 PASS`.
The three failing journeys reproduced the same runtime and protocol gaps.

The native Blaze check reached the build. The first native build exited when
the shared Blaze daemon disappeared during code generation. Its last memory
report showed 23.49 GiB resident and a 15 GiB configured limit.

## 2026-11-28 Asia/Kolkata

All eight journeys pass on `main`. Wrangler 4.168.0.

| Journey | Result | Duration | Observation |
| --- | --- | ---: | --- |
| Cold start | PASS | 1,286 ms | First response 37 ms; first usable rows 92 ms (2 rows). |
| Restart | PASS | 2,917 ms | Resumed at sequence 2, retried the interrupted history page, read three unique rows. |
| Rollback | PASS | 2,139 ms | The older reader withheld all rows; schema 23 and existing data survived. |
| Eviction | PASS | 2,730 ms | First read 22 ms, stale with rows withheld; first usable rows 73 ms after Resume; the only upstream call was the Gateway upgrade. |
| Protocol | PASS | 1,041 ms | Negotiation, 16 stable read tools and parameter errors verified. |
| Warm read | PASS | 2,255 ms | Twenty inbox reads with the history backfill held in flight: p50 5 ms, p95 9 ms, zero upstream calls. Added for BUILD.md order 2 ("verified warm reads make zero Discord calls while a backfill is queued"). |
| Migration | PASS | 2,143 ms | The object's DO database, rebuilt offline as a populated schema-1 store from `schema.rs`, migrated to schema 22, kept its rows, and served a verified inbox. |
| Revoked access | PASS | 1,093 ms | The permission update hid the channel, cached history, old cursor and cached search hit; the DM stayed readable. |

Two harness corrections made the earlier restart and eviction failures go
away:

- **Restart.** The fixture's READY advertised a `ws://127.0.0.1` resume URL.
  The engine saves a checkpoint only for a `wss://gateway*.discord.gg` origin,
  so it never saved one and always sent Identify. The fixture now advertises a
  real-shaped origin; the fixture route still dials the local server.
- **Eviction.** The journey required cached rows with zero upstream calls
  right after eviction. That contradicts RUNTIME.md fast read path 2: access
  may have changed while the object was evicted, so rows stay withheld until
  Resume verifies the session. The journey now checks that rule, and also that
  no known history is refetched.

