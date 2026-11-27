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
  // RUNTIME.md, fast read path 2 (idle restart): answer promptly with access
  // evidence missing and rows withheld, then serve the existing cache once the
  // session is verified, without refetching known history.
  await test.stop();
  const checkpoint = test.discord.calls.length;
  const packets = test.discord.packets.length;
  await test.start();
  const start = performance.now();
  const first = await test.page();
  const firstMs = ms(start);
  assert.ok(first.freshness !== "current" && first.items.length === 0,
    `first read after eviction exposed ${first.items.length} rows before verification (${first.freshness})`);
  const usable = await until("cached rows after the session is verified", async () => {
    const p = await test.page();
    // Resume replays newer messages, so match the rows, not a latest ID.
    return p.source === "cache" && inboxHas(p, channel) && inboxHas(p, dm) ? p : undefined;
  });
  const usableMs = ms(start);
  const handshake = test.discord.packets.slice(packets).find(({ op }) => op === 2 || op === 6);
  assert.equal(handshake?.op, 6, "eviction reconnect sent Identify instead of Resume");
  const calls = test.discord.calls.slice(checkpoint).map(({ method, path }) => `${method} ${path}`);
  const refetched = calls.filter((call) => !call.endsWith(" /gateway"));
  const details = `first read ${firstMs} ms (${first.freshness}, withheld); first usable rows ${usableMs} ms (${usable.items.length} rows); upstream: ${calls.join(", ") || "none"}`;
  assert.equal(refetched.length, 0, `known history refetched after eviction: ${details}`);
  return details;
}
