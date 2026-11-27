import assert from "node:assert/strict";
import { channel, dm, privateText } from "./fixture";
import { type Journey, inboxHas, messageIds, until } from "./harness";

export default async function revokedAccess(test: Journey) {
  test.discord.useCachedSearch();
  await test.start();
  const inbox = await test.waitForInbox("readable scope before permission loss", (p) => inboxHas(p, channel, "501"));
  assert.ok(inbox.items.some((item) => item.channel_id === channel && item.preview?.includes(privateText)));
  const historyArgs = { channel_id: channel, limit: 1 };
  const history = await until("protected history cached before permission loss", async () => {
    const page = await test.page("discord_inbox_history", historyArgs);
    return page.source === "cache" && messageIds(page)[0] === "501" && page.next_cursor ? page : undefined;
  });
  const searchArgs = { guild_id: "10", content: privateText };
  const search = await test.page("discord_inbox_search", searchArgs);
  assert.equal(search.source, "cache");
  assert.deepEqual(messageIds(search), ["501"], "fixture must expose the cached hit before revocation");

  test.discord.revoke();
  const after = await test.waitForInbox("revoked guild channel hidden while the DM remains readable",
    (p) => inboxHas(p, dm) && p.items.every((item) => item.channel_id !== channel));
  assert.ok(!JSON.stringify(after.items).includes(privateText));
  const fresh = await test.page("discord_inbox_history", historyArgs);
  assert.equal(fresh.freshness, "inaccessible", "history must explicitly withhold revoked scope");
  const previous = await test.page("discord_inbox_history", { ...historyArgs, cursor: history.next_cursor });
  const hits = await test.page("discord_inbox_search", searchArgs);
  for (const page of [fresh, previous, hits]) {
    assert.deepEqual(page.items, [], "revoked content returned by history, a previous cursor, or search");
    assert.ok(!JSON.stringify(page).includes(privateText));
  }
  return "permission update hid the channel, cached history, old cursor, and cached search hit; DM stayed readable";
}
