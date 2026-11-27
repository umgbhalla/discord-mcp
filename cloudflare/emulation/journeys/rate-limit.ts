import assert from "node:assert/strict";
import { channel, dm, historyPath } from "./fixture";
import { type Journey, inboxHas, until } from "./harness";

// HOSTS.md Q9 (H13): a 429 on background work persists its deadline. Alarms
// before `retry_after` do not retry it, and reads meanwhile make no calls.
export default async function rateLimit(test: Journey) {
  test.discord.rateLimit(historyPath, 3);
  await test.start({ INBOX_TEST_RECOVERY_MS: "200" });
  await test.waitForInbox("verified inbox", (p) => inboxHas(p, channel) && inboxHas(p, dm));
  await until("the background history page was rate limited", () =>
    test.discord.calls.some(({ path }) => path === historyPath) || undefined);
  const limitedAt = performance.now();
  const before = test.discord.calls.length;
  for (let i = 0; i < 10; i += 1) await test.page();
  await Bun.sleep(1500); // several alarms, all inside the 3 s cooldown
  const during = test.discord.calls.slice(before).map(({ method, path }) => `${method} ${path}`);
  assert.equal(during.length, 0, `work inside the cooldown reached Discord: ${during.join(", ")}`);

  test.discord.unlimit();
  await until("history retried after the cooldown", () =>
    test.discord.calls.slice(before).some(({ path }) => path === historyPath) || undefined, 10_000);
  const waited = Math.round(performance.now() - limitedAt);
  assert.ok(waited >= 2500, `history was retried after ${waited} ms, before retry_after`);
  return `429 held background work ${waited} ms (retry_after 3 s); 10 reads and the alarms meanwhile made 0 calls`;
}
