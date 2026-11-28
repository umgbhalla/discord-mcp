import assert from "node:assert/strict";
import { channel, dm } from "./fixture";
import { type Journey, inboxHas, until } from "./harness";

// H9: concurrent history misses share one upstream page fetch, including
// the preload's when it is already in flight.
export default async function sharedMiss(test: Journey) {
  const dmHistory = `/api/v9/channels/${dm}/messages`;
  test.discord.holdRest(dmHistory);
  await test.start();
  await test.waitForInbox("verified inbox", (p) => inboxHas(p, channel) && inboxHas(p, dm));
  await until("the DM preload request held in flight", () =>
    test.discord.calls.some(({ path }) => path === dmHistory) || undefined);
  const before = test.discord.calls.filter(({ path }) => path === dmHistory).length;
  const reads = Array.from({ length: 5 }, () =>
    test.page("discord_inbox_history", { channel_id: dm, limit: 5 }));
  await Bun.sleep(500);
  test.discord.releaseRest();
  const pages = await Promise.all(reads);
  const fetched = test.discord.calls.filter(({ path }) => path === dmHistory).length - before;
  // The misses fetch the preload's page size, so they join its request.
  assert.equal(fetched, 0, `5 misses beside an in-flight preload made ${fetched} extra upstream calls`);
  assert.ok(pages.every((p) => p.items.length === pages[0].items.length), "the readers saw different pages");
  await until("history cached", async () => {
    const p = await test.page("discord_inbox_history", { channel_id: dm, limit: 5 });
    return p.source === "cache" ? p : undefined;
  });
  return `5 concurrent misses joined the in-flight preload: ${before} upstream call in total, the same page for every reader`;
}
