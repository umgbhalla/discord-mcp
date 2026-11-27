// Drives the locally emulated Worker over MCP HTTP and prints a compact
// transcript of the inbox journey. Usage: bun drive.ts <phase>
const MCP = "http://127.0.0.1:8787/mcp";
const FIXTURE = "http://127.0.0.1:8790";
let id = 0;

async function rpc(method: string, params: unknown = {}) {
  const res = await fetch(MCP, {
    method: "POST",
    headers: { "Content-Type": "application/json", Authorization: "Bearer test-mcp-token" },
    body: JSON.stringify({ jsonrpc: "2.0", id: ++id, method, params }),
  });
  return res.json() as Promise<any>;
}

async function call(name: string, args: unknown = {}) {
  const r = await rpc("tools/call", { name, arguments: args });
  return r.result?.structuredContent ?? r;
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
const brief = (page: any) => ({
  freshness: page.freshness, source: page.source, upstream: page.upstream,
  coverage: page.coverage?.state, retry_after_ms: page.retry_after_ms,
  error: page.error?.code, next: Boolean(page.next_cursor),
  items: (page.items ?? []).map((i: any) => i.kind
    ? `${i.kind}:${i.channel_id}${i.message_id ? "/" + i.message_id : ""} latest=${i.latest_message_id} mentions=${i.mention_count}`
    : `${i.message?.id ?? i.id}@${i.origin}`),
});
const log = (label: string, value: unknown) => console.log(label.padEnd(26), JSON.stringify(value));

const phase = process.argv[2] ?? "journey";
await rpc("initialize", { protocolVersion: "2025-11-25", capabilities: {}, clientInfo: { name: "drive", version: "0" } });

if (phase === "journey") {
  const tools = (await rpc("tools/list")).result.tools.map((t: any) => t.name);
  log("tools", tools.filter((t: string) => t.startsWith("discord_inbox")));
  log("legacy tool count", tools.filter((t: string) => !t.startsWith("discord_inbox")).length);
  log("reply (remote)", (await rpc("tools/call", { name: "discord_inbox_reply", arguments: {} })).result.structuredContent);
  log("inbox cold", brief(await call("discord_inbox")));
  await sleep(1500);
  log("inbox warm", brief(await call("discord_inbox")));
  const first = await call("discord_inbox_history", { channel_id: "100", limit: 3 });
  log("history p1", brief(first));
  log("history p1 again", brief(await call("discord_inbox_history", { channel_id: "100", limit: 3 })));
  const second = await call("discord_inbox_history", { channel_id: "100", limit: 3, cursor: first.next_cursor });
  log("history p2", brief(second));
  log("history p2 replay", brief(await call("discord_inbox_history", { channel_id: "100", limit: 3, cursor: first.next_cursor })));
  log("search indexing", brief(await call("discord_inbox_search", { guild_id: "10", content: "deploy" })));
  const hits = await call("discord_inbox_search", { guild_id: "10", content: "deploy" });
  log("search hits", { ...brief(hits), context: hits.items?.[0]?.context?.map((m: any) => m.id) });
  log("bad cursor", brief(await call("discord_inbox_history", { channel_id: "100", cursor: "nope" })));
}

if (phase === "touch") {
  log("inbox", brief(await call("discord_inbox")));
}

if (phase === "restart") {
  log("inbox after restart", brief(await call("discord_inbox")));
  await sleep(1500);
  log("inbox re-verified", brief(await call("discord_inbox")));
  log("history from store", brief(await call("discord_inbox_history", { channel_id: "100", limit: 3 })));
}

if (phase === "rollback") {
  await fetch(`${FIXTURE}/control/oversized`);
  await fetch(`${FIXTURE}/control/drop`);
  await sleep(300);
  log("inbox (triggers session)", brief(await call("discord_inbox")));
  await sleep(2500);
  log("after failed dispatch", brief(await call("discord_inbox")));
  await fetch(`${FIXTURE}/control/normal`);
  log("reconnect (cold)", brief(await call("discord_inbox")));
  await sleep(1500);
  log("after new READY", brief(await call("discord_inbox")));
}

const requests: string[] = await (await fetch(`${FIXTURE}/control/requests`)).json();
const discord = requests.filter((r) => r.startsWith("GET /api") || r.startsWith("POST") || r.startsWith("PUT") || r.startsWith("WS"));
log("fixture requests", discord);
log("writes or acks", requests.filter((r) => !r.startsWith("GET") && !r.startsWith("WS") || r.includes("/ack")));
