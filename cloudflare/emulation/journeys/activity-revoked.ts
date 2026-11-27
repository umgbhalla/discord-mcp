import assert from "node:assert/strict";
import { channel, dm } from "./fixture";
import { type Journey, inboxHas, until } from "./harness";

// BUILD.md order 4: revoked scope content stays out of unsent webhooks. The
// receiver fails every attempt until access to the channel is revoked; after
// that, the queued event must be cancelled, never delivered.
export default async function activityRevoked(test: Journey) {
  test.discord.failWebhooks(1_000);
  await test.start({
    INBOX_TEST_RECOVERY_MS: "200",
    ACTIVITY_WEBHOOK_ENABLED: "true",
    ACTIVITY_WEBHOOK_URL: `http://127.0.0.1:${test.discord.port}/webhook`,
    ACTIVITY_WEBHOOK_TOKEN: "journey-webhook-token",
  });
  await test.waitForInbox("verified inbox", (p) => inboxHas(p, channel) && inboxHas(p, dm));
  await until("the channel event attempted and failing", () =>
    test.discord.webhooks.some((w) => w.status === 500 && JSON.parse(w.body).channel_id === channel) || undefined, 10_000);
  test.discord.revoke();
  await until("revocation applied", async () => (!inboxHas(await test.page(), channel)) || undefined);
  test.discord.failWebhooks(0);
  const attemptsAtRevoke = test.discord.webhooks.length;
  await Bun.sleep(7_000); // past the 5 s retry backoff, with alarms every 200 ms
  const after = test.discord.webhooks.slice(attemptsAtRevoke).map((w) => JSON.parse(w.body));
  assert.ok(after.every((e) => e.channel_id !== channel), `a revoked channel's event was sent after revocation: ${JSON.stringify(after)}`);
  await test.stop();
  using db = await test.inboxDb();
  const queued = db.query("SELECT count(*) AS n FROM activity_delivery d JOIN activity_event e ON e.id = d.event_id WHERE e.scope = ?")
    .get(channel.padStart(20, "0")) as { n: number };
  assert.equal(queued.n, 0, "the revoked channel still has queued deliveries");
  return `revocation removed the channel's queued delivery in its own transaction; ${after.length} later deliveries, none for the channel`;
}
