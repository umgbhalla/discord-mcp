import assert from "node:assert/strict";
import { channel, dm } from "./fixture";
import { type Journey, inboxHas, ms, until } from "./harness";

// Register G16: an invalid JSON text frame discards the connection, and the
// object Resumes on its own, keeping its session and inbox.
export default async function malformedFrame(test: Journey) {
  await test.start();
  await test.waitForInbox("verified inbox", (p) => inboxHas(p, channel) && inboxHas(p, dm));
  const packets = test.discord.packets.length;
  const start = performance.now();
  test.discord.sendRaw("{not json");
  const resume = await until("Resume after a malformed frame", () =>
    test.discord.packets.slice(packets).find(({ op }) => op === 6 || op === 2), 10_000);
  assert.equal(resume.op, 6, "a malformed frame should lead to Resume, not Identify");
  const page = await until("inbox usable again", async () => {
    const p = await test.page();
    return inboxHas(p, channel) && inboxHas(p, dm) ? p : undefined;
  });
  assert.ok(page.items.length > 0);
  return `a malformed text frame → Resume after ${ms(start)} ms; inbox usable again`;
}
