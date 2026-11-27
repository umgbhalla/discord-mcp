// Modern (2026-07-28) and legacy transcripts against the emulated Worker.
const MCP = "http://127.0.0.1:8787/mcp";
const V = "2026-07-28";
const meta = (v = V) => ({ "io.modelcontextprotocol/protocolVersion": v, "io.modelcontextprotocol/clientInfo": { name: "drive", version: "0" }, "io.modelcontextprotocol/clientCapabilities": {} });
let id = 0;
async function post(body: any, headers: Record<string, string> = {}, method = "POST") {
  const res = await fetch(MCP, { method, headers: { "Content-Type": "application/json", Accept: "application/json, text/event-stream", Authorization: "Bearer test-mcp-token", ...headers }, body: method === "POST" ? JSON.stringify(body) : undefined });
  const text = await res.text();
  let json: any = null; try { json = JSON.parse(text); } catch {}
  return { status: res.status, json };
}
const modern = (m: string, params: any = {}, extra: Record<string, string> = {}) =>
  post({ jsonrpc: "2.0", id: ++id, method: m, params: { ...params, _meta: meta() } }, { "MCP-Protocol-Version": V, "Mcp-Method": m, ...extra });
const show = (label: string, r: any, pick: (j: any) => any) => console.log(label.padEnd(28), r.status, JSON.stringify(pick(r.json)));
const err = (j: any) => j?.error ? { code: j.error.code, data: j.error.data } : j;
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

show("server/discover", await modern("server/discover"), (j) => ({ versions: j.result.supportedVersions, ttlMs: j.result.ttlMs, cacheScope: j.result.cacheScope }));
show("tools/list", await modern("tools/list"), (j) => ({ resultType: j.result.resultType, inbox: j.result.tools.filter((t: any) => t.name.startsWith("discord_inbox")).map((t: any) => t.name) }));
show("tools/call inbox", await modern("tools/call", { name: "discord_inbox", arguments: {} }, { "Mcp-Name": "discord_inbox" }), (j) => ({ resultType: j.result.resultType, freshness: j.result.structuredContent.freshness }));
await sleep(1500);
show("tools/call inbox (b64 name)", await modern("tools/call", { name: "discord_inbox", arguments: {} }, { "Mcp-Name": "=?base64?" + btoa("discord_inbox") + "?=" }), (j) => ({ freshness: j.result.structuredContent.freshness, items: j.result.structuredContent.items.length }));
show("reply (modern)", await modern("tools/call", { name: "discord_inbox_reply", arguments: {} }, { "Mcp-Name": "discord_inbox_reply" }), (j) => j.result.structuredContent);
show("Mcp-Name mismatch", await modern("tools/call", { name: "discord_inbox", arguments: {} }, { "Mcp-Name": "discord_list_guilds" }), err);
show("Mcp-Method mismatch", await modern("tools/list", {}, { "Mcp-Method": "tools/call" }), err);
show("version header missing", await post({ jsonrpc: "2.0", id: ++id, method: "tools/list", params: { _meta: meta() } }, { "Mcp-Method": "tools/list" }), err);
show("header/body version differ", await post({ jsonrpc: "2.0", id: ++id, method: "tools/list", params: { _meta: meta() } }, { "MCP-Protocol-Version": "2099-01-01", "Mcp-Method": "tools/list" }), err);
show("unsupported version", await post({ jsonrpc: "2.0", id: ++id, method: "tools/list", params: { _meta: meta("2099-01-01") } }, { "MCP-Protocol-Version": "2099-01-01", "Mcp-Method": "tools/list" }), err);
show("unknown method", await modern("nope/x"), err);
show("GET", await post(null, {}, "GET"), () => null);
show("legacy initialize", await post({ jsonrpc: "2.0", id: ++id, method: "initialize", params: { protocolVersion: "2025-11-25", capabilities: {}, clientInfo: { name: "l", version: "0" } } }), (j) => j.result.protocolVersion);
show("legacy tools/list", await post({ jsonrpc: "2.0", id: ++id, method: "tools/list" }, { "MCP-Protocol-Version": "2025-11-25" }), (j) => j.result.tools.length);
