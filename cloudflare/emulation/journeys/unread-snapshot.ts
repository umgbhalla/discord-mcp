import assert from "node:assert/strict";
import { channel } from "./fixture";
import { type Journey } from "./harness";

// Registers G17 and G18: without the inbox, discord_unread takes a one-shot
// Gateway snapshot through the route's own connector, and a close code is
// reported for what it means.
export default async function unreadSnapshot(test: Journey) {
  test.discord.sendSupplemental();
  await test.start({ INBOX_ENABLED: "false" });
  const ok = await test.call("discord_unread");
  assert.ok(!ok.isError, `snapshot failed: ${JSON.stringify(ok).slice(0, 300)}`);
  const rows = (ok.structuredContent as { unread: { channel_id: string }[] }).unread;
  assert.ok(rows.some((r) => r.channel_id === channel), `no unread row for #general: ${JSON.stringify(rows)}`);
  assert.ok(test.discord.closes.includes(1000), "the snapshot did not end its session");

  test.discord.rejectCredential();
  const rejected = await test.call("discord_unread");
  assert.ok(rejected.isError && /credential_rejected: .*4004/.test(JSON.stringify(rejected)),
    `a 4004 should read as credential_rejected: ${JSON.stringify(rejected).slice(0, 300)}`);
  return `snapshot through the fixture route returned ${rows.length} unread rows and closed with 1000; a 4004 reads as credential_rejected`;
}
