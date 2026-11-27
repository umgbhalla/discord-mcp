import assert from "node:assert/strict";
import { channel, historyPath } from "./fixture";
import { type Journey, inboxHas, messageIds, until } from "./harness";

export default async function restart(test: Journey) {
  test.discord.holdRest(historyPath);
  await test.start();
  await test.waitForInbox("sequence 2 committed before interruption", (p) => inboxHas(p, channel, "501"));
  await until("a history sync request held in flight", () =>
    test.discord.calls.some(({ path }) => path === historyPath) || undefined);
  const afterCrash = test.discord.packets.length;
  const pending = test.discord.calls.filter(({ path }) => path === historyPath).length;
  await test.stop("SIGKILL");

  test.discord.releaseRest();
  await test.start();
  await test.page();
  const reconnect = await until("Gateway Identify or Resume after crash", () =>
    test.discord.packets.slice(afterCrash).find(({ op }) => op === 2 || op === 6));
  assert.ok(reconnect.op === 6, "restart sent Identify instead of Resume");
  assert.equal(reconnect.d?.seq, 2, "Resume must use the last committed sequence");

  await test.waitForInbox("new dispatch received after Resume", (p) => inboxHas(p, channel, "502"));
  await until("interrupted history work retried after Resume", () =>
    test.discord.calls.filter(({ path }) => path === historyPath).length > pending || undefined);
  const args = { channel_id: channel, limit: 3 };
  const page = await until("recovered history served from cache", async () => {
    const p = await test.page("discord_inbox_history", args);
    return p.source === "cache" && p.freshness === "current" && p.items.length === 3 ? p : undefined;
  });
  assert.deepEqual(messageIds(page), ["502", "501", "500"], "replay dropped or duplicated a message");
  return "resumed at sequence 2, retried the interrupted page, and read three unique rows";
}
