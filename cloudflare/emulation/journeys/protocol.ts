import assert from "node:assert/strict";
import { type Journey, clientInfo, modernVersion } from "./harness";

const existingTools = [
  "discord_find_user", "discord_get_account", "discord_get_message", "discord_inbox",
  "discord_inbox_history", "discord_inbox_search", "discord_list_channels", "discord_list_dms",
  "discord_list_guilds", "discord_list_pins", "discord_list_threads", "discord_read_messages",
  "discord_recent_mentions", "discord_search_messages", "discord_unread",
];
const legacyVersions = ["2025-06-18", "2025-11-25"];

export default async function protocol(test: Journey) {
  await test.start();
  const failures: string[] = [];
  const check = async (label: string, run: () => Promise<void>) => {
    try {
      await run();
    } catch (error) {
      failures.push(`${label}: ${error instanceof Error ? error.message : String(error)}`);
    }
  };

  const modern = await test.modern("tools/list");
  const tools = modern.body.result?.tools;
  await check("modern tools/list", async () => {
    assert.equal(modern.status, 200);
    assert.ok(tools?.length, "empty modern tools/list");
    const names = new Set(tools.map(({ name }) => name));
    assert.equal(names.size, tools.length, "duplicate tool definitions");
    for (const name of existingTools) assert.ok(names.has(name), `missing existing tool ${name}`);
    assert.ok(!names.has("discord_inbox_reply"), "hosted reply tool is exposed");
    for (const tool of tools) {
      assert.ok(tool.inputSchema && tool.outputSchema, `missing schema for ${tool.name}`);
      assert.equal(tool.annotations?.readOnlyHint, true, tool.name);
    }
  });

  await check("modern server/discover", async () => {
    const reply = await test.modern("server/discover");
    assert.equal(reply.status, 200);
    for (const version of [...legacyVersions, modernVersion]) {
      assert.ok(reply.body.result?.supportedVersions?.includes(version), `missing ${version}`);
    }
  });

  for (const [requested, expected] of [
    ...legacyVersions.map((version) => [version, version]),
    ["2025-03-26", "2025-11-25"],
    [modernVersion, modernVersion],
  ]) {
    await check(`initialize ${requested}`, async () => {
      const reply = await test.rpc("initialize", { protocolVersion: requested, capabilities: {}, clientInfo });
      assert.equal(reply.status, 200);
      assert.ok(reply.body.result?.protocolVersion === expected,
        `negotiated ${reply.body.result?.protocolVersion ?? "no version"}; expected ${expected}`);
    });
  }

  const invalid = { name: "discord_inbox", arguments: { limit: "not a number" } };
  function assertInvalid(reply: Awaited<ReturnType<Journey["rpc"]>>) {
    const { status, body } = reply;
    const result = body.result;
    const message = JSON.stringify(result?.structuredContent ?? body.error ?? {});
    assert.ok((result?.isError || body.error?.code === -32602) && /limit|invalid type|invalid param/i.test(message),
      `invalid parameters were not rejected (HTTP ${status}): ${message}`);
  }

  for (const version of legacyVersions) {
    await check(`tools/list and invalid params on ${version}`, async () => {
      const headers = { "MCP-Protocol-Version": version };
      const reply = await test.rpc("tools/list", {}, headers);
      assert.equal(reply.status, 200);
      assert.ok(reply.body.result?.tools);
      assert.deepEqual(reply.body.result.tools, tools);
      assertInvalid(await test.rpc("tools/call", invalid, headers));
    });
  }

  await check("modern invalid params", async () => {
    const encoded = `=?base64?${btoa(invalid.name)}?=`;
    assertInvalid(await test.modern("tools/call", invalid, { "Mcp-Name": encoded }));
  });
  await check("modern header mismatch", async () => {
    const reply = await test.modern("tools/list", {}, { "Mcp-Method": "tools/call" });
    assert.equal(reply.status, 400);
    assert.equal(reply.body.error?.code, -32020);
  });
  await check("modern unsupported version", async () => {
    const reply = await test.modern("tools/list", {}, {}, "2099-01-01");
    assert.equal(reply.status, 400);
    assert.equal(reply.body.error?.code, -32022);
  });
  assert.ok(failures.length === 0, failures.join("; "));
  return `negotiation, ${tools?.length} stable read tools, and parameter errors verified`;
}
