# Working in discord-mcp

The agent working in this repository is the sole implementation owner for its
task. Any agent editing this codebase may make changes of any size, including
drastic repository-wide refactors, to achieve the user's goal.

Keep the root package responsible for startup, the CLI, and stdio. Put Discord
I/O, credentials, and live state in `discord-client`. Put MCP tools, schemas,
and annotations in `discord-mcp-server`. Dependencies flow from the executable
to the libraries and from the MCP server to the Discord client.

Run `deslop-please --allow .deslop-please.allow` from the workspace root after
making structural changes. See the README for the pinned tool installer.
Resolve cycles and field leaks by fixing ownership and the callers' interface.
Review each allowlist change and remove entries when the underlying findings
are fixed. A crate move can change the key for the same finding.

Keep the binary name and MCP contract stable for changes that only reorganize
the code. Use the workspace-wide commands in the README to check the result.
