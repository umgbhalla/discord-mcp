import assert from "node:assert/strict";
import { channel, dm } from "./fixture";
import { type Journey, inboxHas, until } from "./harness";

// H9: concurrent identical history misses share one upstream page fetch.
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
  assert.ok(fetched <= 1, `5 concurrent identical misses made ${fetched} upstream calls`);
  assert.ok(pages.every((p) => p.items.length === pages[0].items.length), "the readers saw different pages");
  await until("history cached", async () => {
    const p = await test.page("discord_inbox_history", { channel_id: dm, limit: 5 });
    return p.source === "cache" ? p : undefined;
  });
  return `5 concurrent identical misses made ${fetched} new upstream call${fetched === 1 ? "" : "s"} (plus ${before} preload) and returned the same page`;
}
