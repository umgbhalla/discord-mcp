import assert from "node:assert/strict";
import { channel, dm } from "./fixture";
import { type Journey, inboxHas, ms, until } from "./harness";

// Register G48: the socket closes when the active window ends, not at the
// next frame or heartbeat, with a resumable code, and does not reconnect.
export default async function idleClose(test: Journey) {
  await test.start({ INBOX_TEST_ACTIVE_WINDOW_MS: "1500" });
  await test.waitForInbox("verified inbox", (p) => inboxHas(p, channel) && inboxHas(p, dm));
  const lastRequest = performance.now();
  await until("the socket closed after the active window", () => (test.discord.open === 0) || undefined, 10_000);
  const closedAfter = ms(lastRequest);
  const code = test.discord.closes.at(-1);
  assert.equal(code, 4000, `idle close should be resumable, got ${code}`);
  assert.ok(closedAfter < 4_000, `the idle close came ${closedAfter} ms after the last request`);
  const handshakes = test.discord.packets.length;
  await Bun.sleep(2_000);
  assert.equal(test.discord.open, 0, "the object reconnected while idle");
  assert.equal(test.discord.packets.length, handshakes, "the object sent Gateway packets while idle");
  return `closed ${closedAfter} ms after the last request (1.5 s window) with 4000; no reconnect while idle`;
}
