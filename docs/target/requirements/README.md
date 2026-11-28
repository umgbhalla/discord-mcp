# Discord parity register

This directory states, requirement by requirement, what this server must do to
match the official Discord client. Each register takes the corresponding audit
in the parent directory and restates every row as a requirement: what Discord
does, what this server does today, what a caller loses, and where the gap lives.

The standard is behavioural and API parity. `06-app-surface.md` is the
acceptance surface: the endpoints and gateway ops the official client used in a
driven session. If every requirement in these registers were met, the server
would expose the same surface with the same semantics as that client.

The [build plan](../BUILD.md) assigns all requirement IDs to work packages and
defines the evidence needed to close them. The [runtime design](../RUNTIME.md)
defines the hosted and native storage and execution model.

## Registers

| Register | Requirements | No recorded gap | Open | Status |
|---|---|---|---|---|
| [`01-message-metadata.md`](01-message-metadata.md) — Message metadata | 326 | 3 | 323 | open |
| [`02-rest-endpoints.md`](02-rest-endpoints.md) — REST surface | 240 | 3 | 237 | open |
| [`03-gateway.md`](03-gateway.md) — Gateway surface | 443 | 220 | 223 | open |
| [`04-unread-state.md`](04-unread-state.md) — Unread and notification state | 153 | 5 | 148 | open |
| [`05-tools-auth.md`](05-tools-auth.md) — Tool surface and platform | 188 | 0 | 188 | open |
| **Total** | **1350** | **231** | **1119** | **open** |

## How a requirement closes

A row is met when the loss it records no longer reproduces. Rows whose
recorded loss is empty (`—`) are counted as having no gap and stay in the
register as evidence. A family is closed
when its `Closes when` line holds and every row in it is met. A register is
closed when every family is closed. Nothing here changes behaviour: this is the
specification a change would be measured against.

## Status vocabulary

| Status | Meaning |
|---|---|
| `missing` | Discord has it; this server does not. |
| `partial` | Present, but only part of the documented behaviour is implemented. |
| `limit` | Present, but capped, reformatted or hard-coded. |
| `dropped` | Discord returns it; this server discards it. |
| `present-mismatch` | Present, but does not match Discord's documented shape. |

## Non-requirement documents

| File | Rows | What it is |
|---|---|---|
| [`../00-identity-layer.md`](../00-identity-layer.md) | 194 | Inventory of every identity-layer line in the tree. Descriptive, not a target. |
| [`06-app-surface.md`](06-app-surface.md) | see file | The acceptance surface: endpoints and ops the official client used, with current coverage. |

## Coverage accounting

| Bucket | Rows |
|---|---|
| Requirements in these registers | 1350 |
| Identity-layer inventory (`00`) | 194 |
| `06` acceptance surface | counted per endpoint, not per row |
| **Recorded total** | **1,544** |

## Source map

| Register | Audit source |
|---|---|
| [`01-message-metadata.md`](01-message-metadata.md) | `01-message-content.md` |
| [`02-rest-endpoints.md`](02-rest-endpoints.md) | `02-rest-endpoints.md` |
| [`03-gateway.md`](03-gateway.md) | `03-gateway.md` |
| [`04-unread-state.md`](04-unread-state.md) | `04-unread-and-notification-state.md` |
| [`05-tools-auth.md`](05-tools-auth.md) | `05-tools-auth-platform.md` |

## Progress log

| Date | Event |
|---|---|
| 2026-11-27 | Registers generated from the audit; 1,350 rows, 0 verified closed, 11 already aligned. |
| 2026-11-27 | Build plan, runtime design and Pantheon end-to-end target committed. Package 7 adds live verification. Orchestrated implementation lanes started for the module split, gateway lifecycle, capability verification, Cloudflare networking, Worker journeys, message data, REST reads, inbox and MCP runtime. |
| 2026-11-27 | d7-capability mapped credential and fixture/live acceptance across all five registers, recorded passive-read and identity dispositions, and added synthetic Discord fixtures. No behavior rows closed. |
| 2026-11-27 | d7-capability resumed after the module split, updated capability evidence links and retired message-type dispositions, and added fixtures for single-message lookup, preload, poll voters, reaction users, read-state versions, and rate-limit scope. The 12 trace routes with no exact requirement remain listed in the capability matrix. |
| 2026-11-27 | d7-capability checked the gate against the current worktree. All 147 fixture files parse and match the index. Portable Wasm Clippy passed. The empty E2E entry point and the Gateway test lint are present in `main`. |
