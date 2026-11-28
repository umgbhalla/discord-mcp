import assert from "node:assert/strict";
import { copyFile, mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { channel, dm } from "./fixture";
import { type Journey, inboxHas, until } from "./harness";

const webhookVars = (port: number) => ({
  INBOX_TEST_RECOVERY_MS: "200",
  ACTIVITY_WEBHOOK_ENABLED: "true",
  ACTIVITY_WEBHOOK_URL: `http://127.0.0.1:${port}/webhook`,
  ACTIVITY_WEBHOOK_TOKEN: "journey-webhook-token",
});

async function databaseFiles(state: string) {
  return Array.fromAsync(new Bun.Glob("**/*.sqlite*").scan({ cwd: state, absolute: true }));
}

// H11, an emulated point-in-time restore: the object's database goes back to
// a snapshot taken while a delivery was still queued. After the restore, reads
// wait for a verified session, and the queued event is re-sent under its
// original ID (the receiver deduplicates by ID); no new ID is minted.
export default async function restore(test: Journey) {
  test.discord.failWebhooks(1_000);
  await test.start(webhookVars(test.discord.port));
  await test.waitForInbox("verified inbox", (p) => inboxHas(p, channel) && inboxHas(p, dm));
  await until("a delivery queued and failing", () =>
    test.discord.webhooks.some((w) => w.status === 500) || undefined, 10_000);
  await test.stop();

  const snapshot = await mkdtemp(join(tmpdir(), "discord-mcp-restore-"));
  const files = await databaseFiles(test.state);
  for (const file of files) await copyFile(file, join(snapshot, basename(file)));
  const queuedId = JSON.parse(test.discord.webhooks.find((w) => w.status === 500)!.body).event_id;

  test.discord.failWebhooks(0);
  await test.start(webhookVars(test.discord.port));
  await until("delivered before the restore", () =>
    test.discord.webhooks.some((w) => w.status === 200) || undefined, 15_000);
  await test.stop();

  for (const file of await databaseFiles(test.state)) await rm(file);
  for (const file of files) await copyFile(join(snapshot, basename(file)), file);
  await rm(snapshot, { recursive: true, force: true });

  const before = test.discord.webhooks.length;
  const packets = test.discord.packets.length;
  await test.start(webhookVars(test.discord.port));
  const first = await test.page();
  assert.ok(first.freshness !== "current" && first.items.length === 0, "the restored store served rows before verification");
  const resent = await until("the queued event re-sent after the restore", () =>
    test.discord.webhooks.slice(before).find((w) => w.status === 200 && JSON.parse(w.body).message_id === "501"), 15_000);
  const handshake = test.discord.packets.slice(packets).find(({ op }) => op === 2 || op === 6);
  assert.ok(handshake, "no Gateway handshake before delivery resumed");
  // One ID per message created, however often it is observed.
  const created = test.discord.webhooks.map((w) => JSON.parse(w.body)).filter((e) => e.kind === "message_created");
  for (const message of new Set(created.map((e) => e.message_id))) {
    const ids = new Set(created.filter((e) => e.message_id === message).map((e) => e.event_id));
    assert.equal(ids.size, 1, `message ${message} produced ${ids.size} event IDs`);
  }
  assert.equal(JSON.parse(resent.body).event_id, queuedId, "the restored delivery used a new event ID");
  return `after the restore, reads were withheld until verified (op ${handshake.op}) and event ${queuedId.slice(0, 12)}… was re-sent under its original ID`;
}
