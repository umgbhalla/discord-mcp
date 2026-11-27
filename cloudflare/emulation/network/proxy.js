// Local service binding. Its only outputs are loopback fixture requests.
export default {
  fetch(request, env) {
    const target = new URL(request.url);
    const upgrade = request.headers.get("Upgrade")?.toLowerCase() === "websocket";
    if (request.method !== "GET" || target.protocol !== "https:") {
      return new Response("unsupported proxy request", { status: 502 });
    }
    if (upgrade && /^gateway(?:-[a-z0-9-]+)?\.discord\.gg$/.test(target.hostname) && target.pathname === "/") {
      target.pathname = "/gateway";
    } else if (upgrade || target.hostname !== "discord.com" || !target.pathname.startsWith("/api/v9/")) {
      return new Response("unsupported proxy target", { status: 502 });
    }
    if (target.pathname.endsWith("/110")) throw new Error("fixture proxy unavailable");
    const port = target.pathname.endsWith("/106") ? env.FIXTURE_RESET_PORT : env.FIXTURE_PORT;
    const local = new URL(target.pathname + target.search, `http://127.0.0.1:${port}`);
    const forward = new Request(local, request);
    if (upgrade) forward.headers.set("X-Fixture-Upstream", target.hostname);
    return fetch(forward, { redirect: "manual" });
  }
};
