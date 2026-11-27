import assert from "node:assert/strict";
import { channel, dm, privateText } from "./fixture";
import { type Journey, inboxHas, until } from "./harness";

// BUILD.md order 4 (C3, X1/X2): an observed message becomes an activity event
// committed with its dispatch, delivered from the account's one alarm. An
// interrupted delivery retries with the same event ID; no content leaves.
export default async function activity(test: Journey) {
  test.discord.failWebhooks(1);
  await test.start({
    INBOX_TEST_RECOVERY_MS: "200",
    ACTIVITY_WEBHOOK_ENABLED: "true",
    ACTIVITY_WEBHOOK_URL: `http://127.0.0.1:${test.discord.port}/webhook`,
    ACTIVITY_WEBHOOK_TOKEN: "journey-webhook-token",
  });
  await test.waitForInbox("verified inbox", (p) => inboxHas(p, channel) && inboxHas(p, dm));
  const delivered = await until("activity delivered after one failure", () => {
    const ok = test.discord.webhooks.filter((w) => w.status === 200);
    return ok.length > 0 && test.discord.webhooks.some((w) => w.status === 500) ? ok : undefined;
  }, 10_000);
  const failed = test.discord.webhooks.find((w) => w.status === 500)!;
  const first = JSON.parse(failed.body);
  const retried = delivered.map((w) => JSON.parse(w.body)).find((e) => e.event_id === first.event_id);
  assert.ok(retried, `retry used a new event ID: failed ${first.event_id}, delivered ${delivered.map((w) => JSON.parse(w.body).event_id)}`);
  assert.equal(retried.message_id, "501");
  assert.ok(test.discord.webhooks.every((w) => !w.body.includes(privateText)), "delivery leaked message content");
  assert.ok(test.discord.webhooks.every((w) => w.authorization?.includes("journey-webhook-token")), "delivery lacked its token");
  return `event ${first.event_id} (${retried.kind}, message 501) failed once with 500, then delivered with the same ID; no content in ${test.discord.webhooks.length} deliveries`;
}
