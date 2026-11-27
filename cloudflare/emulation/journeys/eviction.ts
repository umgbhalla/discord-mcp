import assert from "node:assert/strict";
import { channel, dm, historyPath } from "./fixture";
import { type Journey, inboxHas, messageIds, ms, until } from "./harness";

export default async function eviction(test: Journey) {
  await test.start();
  await test.waitForInbox("verified inbox before eviction",
    (p) => inboxHas(p, channel, "501") && inboxHas(p, dm));
  await until("fixture preloads requested", () => {
    const paths = test.discord.calls.map(({ path }) => path);
    return (paths.includes(historyPath) && paths.includes(`/api/v9/channels/${dm}/messages`)) || undefined;
  });
  const args = { channel_id: channel, limit: 3 };
  await until("verified history before eviction", async () => {
    const page = await test.page("discord_inbox_history", args);
    return page.freshness === "current" && page.source === "cache" &&
      messageIds(page).join(",") === "501,500,499" || undefined;
  });

  // A clean runtime recycle discards the in-memory object but keeps its DB.
  await test.stop();
  const checkpoint = test.discord.calls.length;
  await test.start();
  const start = performance.now();
  const page = await test.page();
  const firstMs = ms(start);
  // The Worker can schedule an outbound socket after returning its response.
  await Bun.sleep(250);
  const calls = test.discord.calls.slice(checkpoint).map(({ method, path }) => `${method} ${path}`);
  const details = `first read ${firstMs} ms, ${page.freshness}, ${page.items.length} rows; ${calls.length} upstream calls (${calls.join(", ") || "none"})`;
  assert.ok(page.source === "cache" && inboxHas(page, channel, "501") && inboxHas(page, dm) && calls.length === 0, details);
  return details;
}
