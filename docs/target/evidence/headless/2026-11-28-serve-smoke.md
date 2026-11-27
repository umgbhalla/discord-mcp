# Headless `serve` smoke check, 2026-11-28

- Build: `cargo build --offline` on `main` plus the L1 change
- Run: `DISCORD_MCP_DATA_DIR=<scratch> DISCORD_MCP_SERVE_PORT=18765 discord-mcp --profile l1-smoke-none serve`
  (an empty profile with no credential, so nothing reaches Discord)

| Check | Result |
|---|---|
| `serve.token` created with mode | `600` |
| POST `/mcp` without a bearer | 401 |
| POST `/mcp` with a wrong bearer | 401 |
| POST `/mcp` with `Origin: http://evil.example` | 403 |
| GET `/x` | 404 |
| `initialize` (2025-06-18) with the token and a loopback origin | negotiated; `serverInfo.name` `discord-mcp` |
| A second `serve` on the same port | refused: `Address already in use` |
| SIGTERM | drained and exited in about 600 ms |

The writer lease (`gateway-writers/{account}.lock`) is claimed at READY, so
the second-writer refusal with a real account is covered by the unit test
`account_has_one_writer_until_its_lease_drops`, not by this smoke run.
