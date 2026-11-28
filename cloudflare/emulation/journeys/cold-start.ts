import assert from "node:assert/strict";
import { channel, dm, privateText } from "./fixture";
import { type Journey, inboxHas, ms } from "./harness";

export default async function coldStart(test: Journey) {
  test.discord.holdReady();
  await test.start();
  const start = performance.now();
  const first = await test.page();
  const firstMs = ms(start);
  assert.ok(["syncing", "stale"].includes(first.freshness), JSON.stringify(first));
  assert.deepEqual(first.items, [], "cold read exposed rows before access verification");

  test.discord.releaseReady();
  const page = await test.waitForInbox("usable inbox rows for the fixture guild channel and DM",
    (p) => inboxHas(p, channel, "501") && inboxHas(p, dm));
  assert.equal(page.source, "cache");
  assert.ok(page.items.find((item) => item.channel_id === channel)?.preview?.includes(privateText));
  // The Worker asks for zlib-stream; the Gateway must really be compressed.
  assert.ok(test.discord.compressedFrames > 0, "the Gateway session was not zlib-stream compressed");
  return `first response ${firstMs} ms; first usable rows ${ms(start)} ms (${page.items.length} rows); ${test.discord.compressedFrames} zlib-stream frames`;
}
