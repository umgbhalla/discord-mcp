import assert from "node:assert/strict";
import { channel, dm, historyPath } from "./fixture";
import { type Journey, inboxHas, messageIds, until } from "./harness";

// BUILD.md order 2, "duplicate alarms are harmless" (H5). With the recovery
// wake shortened on the fixture route, many alarms fire while one backfill
// lease is held open; none may claim the job again.
export default async function alarm(test: Journey) {
  test.discord.holdRest(historyPath);
  await test.start({ INBOX_TEST_RECOVERY_MS: "200" });
  await test.waitForInbox("verified inbox", (p) => inboxHas(p, channel) && inboxHas(p, dm));
  await until("a history backfill held in flight", () =>
    test.discord.calls.some(({ path }) => path === historyPath) || undefined);
  await Bun.sleep(2000); // about ten recovery alarms
  const held = test.discord.calls.filter(({ path }) => path === historyPath).length;
  assert.equal(held, 1, `alarms re-claimed a leased backfill: ${held} history requests`);

  test.discord.releaseRest();
  const page = await until("backfilled history", async () => {
    const p = await test.page("discord_inbox_history", { channel_id: channel, limit: 3 });
    return p.source === "cache" && p.freshness === "current" && p.items.length === 3 ? p : undefined;
  });
  assert.deepEqual(messageIds(page), ["501", "500", "499"], "duplicate alarms duplicated rows");
  return "about ten alarms during one held backfill made 1 history request; rows unique after release";
}
