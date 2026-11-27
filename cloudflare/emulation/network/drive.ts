import { deepStrictEqual, equal, match, ok } from "node:assert/strict";

const [, , mode, worker, fixture] = process.argv;
let requestId = 0;
let failures = 0;

async function mcp(name: string, args: Record<string, string> = {}) {
  const response = await fetch(`${worker}/mcp`, {
    method: "POST",
    headers: {
      Authorization: "Bearer test-mcp-token",
      "Content-Type": "application/json",
      Accept: "application/json, text/event-stream",
    },
    body: JSON.stringify({ jsonrpc: "2.0", id: ++requestId,
      method: "tools/call", params: { name, arguments: args } }),
    signal: AbortSignal.timeout(12000),
  });
  equal(response.status, 200);
  const body = await response.json();
  ok(body.result, JSON.stringify(body));
  return body.result as { isError?: boolean; structuredContent: { id?: string; error?: string } };
}

const read = (id: number) => mcp("discord_get_message", { channel_id: "100", message_id: String(id) });
const path = (id: number) => `GET /api/v9/channels/100/messages/${id}`;
const logs = async () => (await fetch(`${fixture}/control/requests`)).json() as Promise<string[]>;
const count = (requests: string[], prefix: string) => requests.filter((entry) => entry.startsWith(prefix)).length;

async function scenario(name: string, check: () => Promise<void>) {
  const start = performance.now();
  try {
    await check();
    console.log(`PASS ${mode} ${name} ${(performance.now() - start).toFixed(1)} ms`);
  } catch (error) {
    failures += 1;
    console.error(`FAIL ${mode} ${name}`, error);
  }
}

async function restError(id: number, error: RegExp, observed = path(id), attempts = 1) {
  const before = await logs();
  const start = performance.now();
  const result = await read(id);
  const elapsed = performance.now() - start;
  equal(result.isError, true);
  match(result.structuredContent.error ?? "", error);
  const after = await logs();
  equal(count(after, observed) - count(before, observed), attempts);
  return elapsed;
}

async function probe(gatewayMode: string, resume?: string, upgrades = 1) {
  const change = await fetch(`${fixture}/control/network/gateway?mode=${gatewayMode}`);
  equal(change.status, 200);
  const before = await logs();
  const suffix = resume === undefined ? "" : `?resume=${encodeURIComponent(resume)}`;
  const result = await fetch(`${worker}/network/gateway${suffix}`, { signal: AbortSignal.timeout(12000) });
  equal(result.status, 200);
  const body = await result.json();
  const after = await logs();
  equal(count(after, "GET /gateway?") - count(before, "GET /gateway?"), upgrades);
  equal(count(after, "WS op 6") - count(before, "WS op 6"), body.resumed === true ? 1 : 0);
  return body;
}

async function latency(startId: number) {
  const warmup = await read(startId);
  equal(warmup.structuredContent.id, String(startId));
  const before = await logs();
  const samples: number[] = [];
  for (let id = startId + 1; id <= startId + 20; id += 1) {
    const start = performance.now();
    const result = await read(id);
    samples.push(performance.now() - start);
    equal(result.structuredContent.id, String(id));
  }
  const after = await logs();
  for (let id = startId + 1; id <= startId + 20; id += 1) {
    equal(count(after, path(id)) - count(before, path(id)), 1);
  }
  samples.sort((a, b) => a - b);
  console.log(`LATENCY ${mode} n=20 p50=${samples[9].toFixed(1)} ms p95=${samples[18].toFixed(1)} ms`);
}

if (mode === "fixture") {
  await scenario("REST uncached latency", () => latency(1000));
  await scenario("REST 429 body retry_after", async () => { await restError(103, /HTTP 429.*1\.25 seconds/); });
  await scenario("REST 429 header retry_after", async () => { await restError(104, /HTTP 429.*2\.5 seconds/); });
  await scenario("REST 429 without retry_after", async () => { await restError(112, /HTTP 429\)$/); });
  await scenario("REST 202 indexing", async () => { await restError(111, /still indexing/); });
  await scenario("REST 503", async () => { await restError(105, /upstream unavailable.*503/); });
  await scenario("REST response stream interrupted", async () => { await restError(106, /connection interrupted/); });
  await scenario("REST 401 re-auth", async () => { await restError(107, /HTTP 401.*Re-authenticate/); });
  await scenario("REST redirect stops", async () => {
    await restError(108, /HTTP 302/);
    equal(count(await logs(), "GET /network/redirect-leak"), 0);
  });
  await scenario("REST oversized JSON", async () => { await restError(109, /exceeded the size limit/); });
  await scenario("Gateway upgrade 429", async () => {
    match((await probe("429")).error, /HTTP 429.*1\.25 seconds/);
  });
  for (const [code, action] of [[4000, "Resume"], [4004, "RejectCredential"], [4007, "Identify"],
    [4008, "Throttle"], [4014, "Stop"], [4016, "Stop"]] as const) {
    await scenario(`Gateway close ${code}`, async () => {
      deepStrictEqual(await probe(String(code)), { code, action, resumed: false });
    });
  }
  await scenario("Gateway rejects off-origin resume URL", async () => {
    match((await probe("resume", "ws://192.0.2.1/gateway", 0)).error, /Invalid Discord Gateway resume URL/);
  });
  for (const [id, label] of [[101, "headers"], [102, "body"]] as const) {
    await scenario(`REST slow ${label} deadline`, async () => {
      const elapsed = await restError(id, /REST request timed out/);
      ok(elapsed >= 4800 && elapsed < 7800, String(elapsed));
    });
  }
  await scenario("REST 429 survives a body deadline", async () => {
    const elapsed = await restError(113, /HTTP 429\)$/);
    ok(elapsed >= 4800 && elapsed < 7800, String(elapsed));
  });
  await scenario("Gateway upgrade deadline", async () => {
    const start = performance.now();
    match((await probe("slow")).error, /upgrade timed out/);
    const elapsed = performance.now() - start;
    ok(elapsed >= 4800 && elapsed < 7800, String(elapsed));
  });
} else if (mode === "binding") {
  await scenario("bound REST uncached latency", () => latency(1100));
  await scenario("bound REST 429 one attempt", async () => { await restError(103, /HTTP 429.*1\.25 seconds/); });
  await scenario("bound REST TCP reset", async () => {
    await restError(106, /Could not reach Discord via DISCORD_EGRESS|Discord upstream unavailable/, "TCP reset");
  });
  await scenario("bound proxy outage fails closed", async () => {
    await restError(110, /Could not reach Discord via DISCORD_EGRESS|Discord upstream unavailable/, path(110), 0);
  });
  await scenario("bound Gateway upgrade 429 one attempt", async () => {
    match((await probe("429")).error, /HTTP 429.*1\.25 seconds/);
  });
  await scenario("bound Gateway upgrade 503 one attempt", async () => {
    match((await probe("unavailable")).error, /Discord upstream unavailable.*503/);
  });
  await scenario("Gateway streams and resumes through binding", async () => {
    const resumeHost = "gateway-europe.discord.gg";
    const before = await logs();
    deepStrictEqual(await probe("resume", `wss://${resumeHost}/?v=666`), {
      code: 1000, action: "Identify", resumed: true,
    });
    const after = await logs();
    equal(count(after, `PROXY ${resumeHost}`) - count(before, `PROXY ${resumeHost}`), 1);
    equal(count(after, "GET /gateway?encoding=json&v=9") - count(before, "GET /gateway?encoding=json&v=9"), 1);
  });
  await scenario("bound REST timeout one attempt", async () => {
    const elapsed = await restError(101, /REST request timed out/);
    ok(elapsed >= 4800 && elapsed < 7800, String(elapsed));
  });
} else if (mode === "invalid" || mode === "missing" || mode === "fixture-unselected") {
  await scenario("route misconfiguration fails closed", async () => {
    const expected = {
      invalid: /must be public, binding, or fixture/,
      missing: /requires a DISCORD_EGRESS/,
      "fixture-unselected": /endpoint overrides require DISCORD_NETWORK_ROUTE=fixture/,
    }[mode];
    await restError(105, expected, path(105), 0);
    match((await probe("429", undefined, 0)).error, expected);
  });
} else {
  throw new Error(`Unknown network scenario group ${mode}`);
}
process.exitCode = failures ? 1 : 0;
