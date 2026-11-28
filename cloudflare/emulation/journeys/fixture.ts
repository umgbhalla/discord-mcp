import { createDeflate, constants, type Deflate } from "node:zlib";
import assert from "node:assert/strict";
import type { Server, ServerWebSocket } from "bun";

export const channel = "100";
export const dm = "200";
export const privateText = "journey-private-501";
export const historyPath = `/api/v9/channels/${channel}/messages`;
const session = "journey-session";
const permissions = String((1 << 10) | (1 << 11) | (1 << 16));

export const accountToken = "fixture-token";
export const mcpToken = "test-mcp-token";
export const message = (id: number, content: string) => ({
  id: String(id), channel_id: channel, guild_id: "10", content,
  author: { id: "2", username: "bob" }, timestamp: "2026-11-27T00:00:00Z",
});

interface GatewayPacket {
  op: number;
  d?: { token?: string; session_id?: string; seq?: number };
}

// The shared fixture binds a fixed port. Give it its own loopback port so
// another lane's emulation can run at the same time.
export async function startSharedDiscord() {
  const serve = Bun.serve;
  let fixture: Server<unknown> | undefined;
  Bun.serve = ((options: Bun.Serve.Options<unknown>) => {
    fixture = serve({ ...options, unix: undefined, hostname: "127.0.0.1", port: 0 });
    return fixture;
  }) as typeof Bun.serve;
  try {
    await import(new URL("../discord.ts", import.meta.url).href);
    assert.ok(fixture, "shared Discord fixture did not start");
    return fixture;
  } finally {
    Bun.serve = serve;
  }
}

export function startDiscordProxy(upstream: URL) {
  const calls: { method: string; path: string }[] = [];
  const packets: GatewayPacket[] = [];
  type SocketData = { zlib?: { deflate: Deflate; queue: Promise<void> } };
  type Socket = ServerWebSocket<SocketData>;
  const sockets = new Set<Socket>();
  let ready = true;
  let releaseReady = () => {};
  let readyGate = Promise.resolve();
  let heldPath: string | undefined;
  let releaseRest = () => {};
  let restGate = Promise.resolve();
  let searchIndexing = false;
  let revoked = false;
  let rejected = false;
  let refuseResume = false;
  let supplemental = false;
  let dropSessions = false;
  const closes: number[] = [];
  let compressed = 0;
  const webhooks: { body: string; authorization: string | null; status: number }[] = [];
  let webhookFailures = 0;
  let limited: { path: string; retryAfter: number } | undefined;

  // zlib-stream when the client asked for it: one deflate context per socket,
  // a sync flush after every payload, frames sent in order.
  const out = (ws: Socket, payload: string | Uint8Array) => {
    const zlib = ws.data?.zlib;
    if (!zlib) {
      ws.send(payload);
      return;
    }
    zlib.queue = zlib.queue.then(() => new Promise<void>((done) => {
      const chunks: Buffer[] = [];
      const collect = (chunk: Buffer) => chunks.push(chunk);
      zlib.deflate.on("data", collect);
      zlib.deflate.write(typeof payload === "string" ? payload : Buffer.from(payload));
      zlib.deflate.flush(constants.Z_SYNC_FLUSH, () => {
        zlib.deflate.off("data", collect);
        if (ws.readyState === 1) {
          ws.send(Buffer.concat(chunks));
          compressed += 1;
        }
        done();
      });
    }));
  };
  const send = (ws: Socket, packet: object) => out(ws, JSON.stringify(packet));
  const dispatch = (ws: Socket, s: number, t: string, d: object) =>
    send(ws, { op: 0, s, t, d });
  const server = Bun.serve<SocketData>({
    hostname: "127.0.0.1",
    port: 0,
    async fetch(req, server) {
      const url = new URL(req.url);
      // The activity receiver is not Discord: it is outside the upstream count.
      if (url.pathname === "/webhook") {
        const status = webhookFailures > 0 ? (webhookFailures--, 500) : 200;
        webhooks.push({ body: await req.text(), authorization: req.headers.get("authorization"), status });
        return new Response(status === 200 ? "ok" : "fail", { status });
      }
      calls.push({ method: req.method, path: url.pathname });
      const compress = url.searchParams.get("compress") === "zlib-stream";
      const data: SocketData = compress ? { zlib: { deflate: createDeflate(), queue: Promise.resolve() } } : {};
      if (url.pathname === "/gateway" && server.upgrade(req, { data })) return;
      if (req.method !== "GET" || /\/ack(?:\/|$)/.test(url.pathname)) {
        return new Response("fixture permits passive reads only", { status: 405 });
      }
      if (url.pathname === heldPath) await restGate;
      if (limited && url.pathname === limited.path) {
        return Response.json({ message: "You are being rate limited.", retry_after: limited.retryAfter, global: false },
          { status: 429, headers: { "Retry-After": String(Math.ceil(limited.retryAfter)) } });
      }
      if (revoked && url.pathname === historyPath) {
        return Response.json({ message: "Missing Access", code: 50001 }, { status: 403 });
      }
      if (searchIndexing && url.pathname === "/api/v9/guilds/10/messages/search") {
        return Response.json({ code: 110000, retry_after: 2 }, { status: 202 });
      }
      return fetch(new URL(url.pathname + url.search, upstream), {
        headers: req.headers,
        redirect: "manual",
      });
    },
    websocket: {
      open(ws) {
        sockets.add(ws);
        send(ws, { op: 10, d: { heartbeat_interval: 45_000 } });
      },
      close(ws, code) {
        sockets.delete(ws);
        closes.push(code);
      },
      async message(ws, raw) {
        const packet: GatewayPacket = JSON.parse(String(raw));
        packets.push(packet);
        // Heartbeat ACK is Gateway housekeeping, not a message read receipt.
        if (packet.op === 1) send(ws, { op: 11, d: null });
        if (dropSessions && (packet.op === 2 || packet.op === 6)) {
          ws.close(4000, "Unknown error");
          return;
        }
        if (rejected && (packet.op === 2 || packet.op === 6)) {
          ws.close(4004, "Authentication failed.");
          return;
        }
        if (packet.op === 2 && packet.d?.token === accountToken) {
          if (!ready) await readyGate;
          dispatch(ws, 1, "READY", {
            session_id: session,
            // A real-shaped origin: the engine only saves a checkpoint for one, and the
            // fixture route ignores it and reconnects to this server.
            resume_gateway_url: "wss://gateway-us-east1-b.discord.gg",
            user: { id: "1", username: "me" },
            users: [{ id: "2", username: "bob" }],
            guilds: [{
              id: "10", properties: { name: "G", owner_id: "9" },
              roles: [{ id: "10", permissions }],
              channels: [{ id: channel, name: "general", type: 0, last_message_id: "500" }],
            }],
            private_channels: [{ id: dm, type: 1, recipient_ids: ["2"], last_message_id: "700" }],
            read_state: { entries: [
              { id: channel, last_message_id: "400", mention_count: 1 },
              { id: dm, last_message_id: "650", mention_count: 0 },
            ] },
          });
          dispatch(ws, 2, "MESSAGE_CREATE", message(501, privateText));
          if (supplemental) dispatch(ws, 3, "READY_SUPPLEMENTAL", { guilds: [], merged_presences: { friends: [], guilds: [] } });
        }
        if (packet.op === 6) {
          if (refuseResume) {
            send(ws, { op: 9, d: false });
            return;
          }
          if (packet.d?.token !== accountToken || packet.d.session_id !== session || packet.d.seq !== 2) {
            send(ws, { op: 9, d: false });
            return;
          }
          dispatch(ws, 3, "MESSAGE_CREATE", message(501, privateText));
          dispatch(ws, 4, "MESSAGE_CREATE", message(502, "journey-after-resume"));
          dispatch(ws, 5, "RESUMED", {});
        }
      },
    },
  });

  return {
    calls,
    packets,
    port: server.port,
    holdReady() {
      ready = false;
      readyGate = new Promise((resolve) => { releaseReady = resolve; });
    },
    releaseReady() {
      ready = true;
      releaseReady();
    },
    holdRest(path: string) {
      heldPath = path;
      restGate = new Promise((resolve) => { releaseRest = resolve; });
    },
    releaseRest() {
      heldPath = undefined;
      releaseRest();
    },
    useCachedSearch() {
      searchIndexing = true;
    },
    revoke() {
      assert.equal(sockets.size, 1, "revocation requires the active Gateway");
      revoked = true;
      for (const ws of sockets) {
        dispatch(ws, 3, "CHANNEL_UPDATE", {
          id: channel, guild_id: "10", type: 0, name: "general", last_message_id: "501",
          permission_overwrites: [{ id: "10", type: 0, allow: "0", deny: permissions }],
        });
      }
    },
    webhooks,
    closes,
    get compressedFrames() {
      return compressed;
    },
    get open() {
      return sockets.size;
    },
    /** Fail the next `count` activity deliveries with HTTP 500. */
    failWebhooks(count: number) {
      webhookFailures = count;
    },
    /** Close every handshake with 4000, as Discord did on 2026-11-28. */
    dropEverySession() {
      dropSessions = true;
    },
    /** Follow READY with READY_SUPPLEMENTAL, as a full session does. */
    sendSupplemental() {
      supplemental = true;
    },
    /** Send raw text on the live socket (for malformed frames). */
    sendRaw(text: string) {
      for (const ws of sockets) out(ws, text);
    },
    /** Ask the live session to reconnect (op 7 RECONNECT). */
    requestReconnect() {
      assert.equal(sockets.size, 1, "op 7 requires the active Gateway");
      for (const ws of sockets) send(ws, { op: 7, d: null });
    },
    /** Send a dispatch as a text frame on the live socket. */
    dispatchText(seq: number, t: string, d: object) {
      for (const ws of sockets) dispatch(ws, seq, t, d);
    },
    /** Send a dispatch as a binary frame of UTF-8 JSON on the live socket. */
    dispatchBinary(seq: number, t: string, d: object) {
      assert.equal(sockets.size, 1, "a binary dispatch requires the active Gateway");
      for (const ws of sockets) out(ws, new TextEncoder().encode(JSON.stringify({ op: 0, s: seq, t, d })));
    },
    /** Answer every Resume with INVALID_SESSION (d: false). */
    refuseResume() {
      refuseResume = true;
    },
    /** Answer 429 for `path` until `unlimit()`. */
    rateLimit(path: string, retryAfter: number) {
      limited = { path, retryAfter };
    },
    unlimit() {
      limited = undefined;
    },
    /** Discord now rejects the credential: close 4004 on every handshake. */
    rejectCredential() {
      rejected = true;
      for (const ws of sockets) ws.close(4004, "Authentication failed.");
    },
    assertPassive() {
      assert.ok(calls.every(({ method, path }) => method === "GET" && !/\/ack(?:\/|$)/.test(path)),
        "Worker attempted a Discord write or message acknowledgement");
    },
    stop() {
      releaseReady();
      releaseRest();
      return server.stop(true);
    },
  };
}
