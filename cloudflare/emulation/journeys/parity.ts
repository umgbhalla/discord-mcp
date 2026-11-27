import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { type Journey, clientInfo, until } from "./harness";

type Tool = { name: string; inputSchema?: unknown; outputSchema?: unknown; annotations?: unknown };
const legacy = "2025-06-18";

/** One MCP request to a streamable HTTP endpoint, JSON or SSE framed. */
async function post(url: string, token: string, body: object, session?: string) {
  const response = await fetch(url, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      Accept: "application/json, text/event-stream",
      Authorization: `Bearer ${token}`,
      "MCP-Protocol-Version": legacy,
      ...(session ? { "Mcp-Session-Id": session } : {}),
    },
    body: JSON.stringify(body),
    signal: AbortSignal.timeout(4_000),
  });
  const text = await response.text();
  const json = text.startsWith("{") ? text : text.split("\n").filter((l) => l.startsWith("data: {")).at(-1)?.slice(6);
  return { status: response.status, session: response.headers.get("mcp-session-id") ?? undefined, body: json ? JSON.parse(json) : undefined };
}

async function nativeTools(binary: string): Promise<Tool[]> {
  const dir = await mkdtemp(join(tmpdir(), "discord-mcp-parity-"));
  const port = 20_000 + Math.floor(Math.random() * 20_000);
  // The Worker fixture enables the inbox, so the native host does too.
  const env = { ...process.env, DISCORD_MCP_DATA_DIR: dir, DISCORD_MCP_SERVE_PORT: String(port), DISCORD_MCP_INBOX: "1" };
  delete env.DISCORD_TOKEN;
  // An empty profile: no credential, so the native host never reaches Discord.
  const child = spawn(binary, ["--profile", "parity-no-login", "serve"], { env, stdio: "ignore" });
  try {
    const token = await until("serve.token written", async () => {
      try { return (await readFile(join(dir, "serve.token"), "utf8")).trim() || undefined; } catch { return undefined; }
    });
    const url = `http://127.0.0.1:${port}/mcp`;
    const init = await until("native serve answering", async () => {
      try { return await post(url, token, { jsonrpc: "2.0", id: 1, method: "initialize", params: { protocolVersion: legacy, capabilities: {}, clientInfo } }); } catch { return undefined; }
    });
    assert.equal(init.status, 200, "native initialize");
    await post(url, token, { jsonrpc: "2.0", method: "notifications/initialized" }, init.session);
    const list = await post(url, token, { jsonrpc: "2.0", id: 2, method: "tools/list", params: {} }, init.session);
    return list.body.result.tools;
  } finally {
    child.kill("SIGTERM");
    await rm(dir, { recursive: true, force: true });
  }
}

// HOSTS.md Q4 (L4): every tool both HTTP hosts list has one definition.
export default async function parity(test: Journey) {
  const binary = process.env.DISCORD_MCP_BIN ?? join(import.meta.dir, "../../../target/debug/discord-mcp");
  assert.ok(existsSync(binary), `build the native binary first (cargo build), or set DISCORD_MCP_BIN; missing ${binary}`);
  await test.start();
  await test.rpc("initialize", { protocolVersion: legacy, capabilities: {}, clientInfo });
  const hosted: Tool[] = (await test.rpc("tools/list")).body.result.tools;
  const native = new Map((await nativeTools(binary)).map((tool) => [tool.name, tool]));
  const shared = hosted.filter((tool) => native.has(tool.name));
  const differing = shared.filter((tool) => {
    const other = native.get(tool.name)!;
    try {
      assert.deepEqual({ i: tool.inputSchema, o: tool.outputSchema, a: tool.annotations },
        { i: other.inputSchema, o: other.outputSchema, a: other.annotations });
      return false;
    } catch { return true; }
  }).map((tool) => tool.name);
  const hostedOnly = hosted.filter((tool) => !native.has(tool.name)).map((tool) => tool.name);
  assert.deepEqual(hostedOnly, [], "hosted lists tools the native host does not");
  assert.deepEqual(differing, [], `shared tools differ between hosts: ${differing.join(", ")}`);
  return `${shared.length} shared tools have identical schemas and annotations on the Worker and native serve`;
}
