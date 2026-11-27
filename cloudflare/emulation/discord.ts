// A fake Discord for local Worker emulation: a gateway that sends READY and
// scripted dispatches, and REST pages for history, search and mentions.
// Every request is logged so the transcript can prove what was (not) called.
import { createServer } from "node:net";

const port = Number(Bun.env.FIXTURE_PORT ?? 8790);
const requests: string[] = [];
let gatewayMode = "normal";
type GatewayData = { mode: string };

if (Bun.env.FIXTURE_RESET_PORT) {
  createServer((socket) => {
    socket.once("data", () => {
      requests.push("TCP reset");
      socket.resetAndDestroy();
    });
  }).listen(Number(Bun.env.FIXTURE_RESET_PORT), "127.0.0.1");
}
let searchCalls = 0;
let connections = 0;
const sockets = new Set<any>();
let script: "normal" | "oversized" = "normal";

const ready = () => ({
  user: { id: "1", username: "me" },
  users: [{ id: "2", username: "bob" }],
  guilds: [{
    id: "10", properties: { name: "G", owner_id: "9" },
    roles: [{ id: "10", permissions: String((1 << 10) | (1 << 16) | (1 << 11)) }],
    channels: [
      { id: "100", name: "general", type: 0, last_message_id: "500" },
      { id: "101", name: "read", type: 0, last_message_id: "300" },
    ],
  }],
  private_channels: [{ id: "200", type: 1, recipient_ids: ["2"], last_message_id: "700" }],
  read_state: { entries: [
    { id: "100", last_message_id: "400", mention_count: 1 },
    { id: "101", last_message_id: "300" },
    { id: "200", last_message_id: "650" },
  ] },
});

const message = (id: number, channel = "100") => ({
  id: String(id), channel_id: channel, guild_id: channel === "100" ? "10" : undefined,
  content: `m${id}`, author: { id: "2", username: "bob" }, timestamp: "2026-11-27T00:00:00Z",
});

Bun.serve<GatewayData>({
  hostname: "127.0.0.1",
  port,
  async fetch(req, server) {
    const url = new URL(req.url);
    requests.push(`${req.method} ${url.pathname}${url.search}`);
    if (url.pathname === "/gateway") {
      if (gatewayMode === "slow") {
        await Bun.sleep(8000);
        return new Response(null, { status: 503 });
      }
      if (gatewayMode === "429") {
        return Response.json({ retry_after: 1.25 }, { status: 429 });
      }
      if (gatewayMode === "unavailable") {
        return new Response(null, { status: 503 });
      }
      const proxyOrigin = req.headers.get("X-Fixture-Upstream");
      if (proxyOrigin) requests.push(`PROXY ${proxyOrigin}`);
      if (server.upgrade(req, { data: { mode: gatewayMode } })) return;
    }
    if (url.pathname === "/control/network/gateway") {
      gatewayMode = url.searchParams.get("mode") ?? "normal";
      return new Response("ok");
    }
    if (url.pathname === "/control/requests") return Response.json(requests);
    if (url.pathname === "/control/oversized") { script = "oversized"; return new Response("ok"); }
    if (url.pathname === "/control/normal") { script = "normal"; return new Response("ok"); }
    if (url.pathname === "/control/drop") { for (const ws of sockets) ws.close(4000, "fixture drop"); sockets.clear(); return new Response("ok"); }
    const auth = req.headers.get("authorization");
    if (auth !== "fixture-token") return new Response("{}", { status: 401 });
    if (url.pathname === "/network/redirect-leak") return Response.json({ redirected: true });
    const oneMessage = url.pathname.match(/^\/api\/v9\/channels\/100\/messages\/(\d+)$/);
    if (oneMessage) {
      const id = Number(oneMessage[1]);
      switch (id) {
        case 101: await Bun.sleep(8000); break;
        case 102:
        case 106:
          return new Response(new ReadableStream({
            async start(controller) {
              controller.enqueue(new TextEncoder().encode("{"));
              await Bun.sleep(id === 102 ? 8000 : 40);
              if (id === 102) { controller.enqueue(new TextEncoder().encode("}")); controller.close(); }
              else controller.error(new Error("fixture connection interrupted"));
            },
          }), { headers: { "Content-Type": "application/json" } });
        case 103: return Response.json({ retry_after: 1.25, global: false }, { status: 429 });
        case 104: return new Response(null, { status: 429, headers: { "Retry-After": "2.5" } });
        case 105: return Response.json({ message: "fixture unavailable" }, { status: 503 });
        case 107: return Response.json({ message: "401: Unauthorized" }, { status: 401 });
        case 108: return Response.redirect(new URL("/network/redirect-leak", url), 302);
        case 109: return new Response("x".repeat(8 * 1024 * 1024 + 1));
        case 111: return Response.json({ code: 110000, retry_after: 2 }, { status: 202 });
        case 112: return new Response("<html>Too many requests</html>", { status: 429 });
        case 113:
          await Bun.sleep(4750);
          return new Response(new ReadableStream({
            async start(controller) {
              const encoder = new TextEncoder();
              controller.enqueue(encoder.encode("{"));
              await Bun.sleep(1000);
              controller.enqueue(encoder.encode('"retry_after":1.25}'));
              controller.close();
            },
          }), { status: 429, headers: { "Content-Type": "application/json" } });
      }
      return Response.json(message(id));
    }
    if (url.pathname === "/api/v9/users/@me/mentions") return Response.json([]);
    const history = url.pathname.match(/^\/api\/v9\/channels\/(\d+)\/messages$/);
    if (history) {
      const limit = Number(url.searchParams.get("limit") ?? 25);
      const before = Number(url.searchParams.get("before") ?? 501);
      const out = [];
      for (let id = before - 1; id > 490 && out.length < limit; id--) out.push(message(id, history[1]));
      return Response.json(out);
    }
    if (url.pathname === "/api/v9/guilds/10/messages/search") {
      searchCalls += 1;
      if (searchCalls === 1) return Response.json({ code: 110000, retry_after: 2 }, { status: 202 });
      return Response.json({ total_results: 1, messages: [[
        { ...message(499), hit: false },
        { ...message(500), content: "deploy plan", hit: true },
      ]] });
    }
    return new Response("{}", { status: 404 });
  },
  websocket: {
    open(ws) {
      connections += 1;
      sockets.add(ws);
      ws.send(JSON.stringify({ op: 10, d: { heartbeat_interval: 45000 } }));
      const code = Number(ws.data.mode);
      if (Number.isInteger(code)) ws.close(code, "fixture close");
    },
    message(ws, raw) {
      const packet = JSON.parse(String(raw));
      requests.push(`WS op ${packet.op}`);
      if (packet.op === 6 && ws.data.mode === "resume" && packet.d?.session_id === "fixture-session"
        && packet.d.token === "fixture-token" && packet.d.seq === 2) {
        ws.send(JSON.stringify({ op: 0, s: 3, t: "RESUMED", d: {} }));
        ws.close(1000, "fixture resumed");
      }
      if (packet.op !== 2) return;
      ws.send(JSON.stringify({ op: 0, s: 1, t: "READY", d: ready() }));
      ws.send(JSON.stringify({ op: 0, s: 2, t: "MESSAGE_CREATE", d: { ...message(501), content: "deploy now" } }));
      if (script === "oversized") {
        // Larger than a Durable Object row may hold: the whole dispatch
        // must roll back, including the scope's last_message_id.
        const huge = { ...message(950), content: "rejected by the injected fault" };
        setTimeout(() => {
          ws.send(JSON.stringify({ op: 0, s: 3, t: "MESSAGE_CREATE", d: huge }));
          setTimeout(() => ws.close(4000, "fixture reconnect"), 300);
        }, 100);
      }
    },
  },
});
console.log(`fixture listening on ${port} (connections tracked: ${connections})`);
