import assert from "node:assert/strict";
import { channel, dm } from "./fixture";
import { type Journey, inboxHas, until } from "./harness";

// H4: when Discord refuses Resume (INVALID_SESSION, d: false) the object
// starts a new session with Identify and becomes usable again.
export default async function invalidSession(test: Journey) {
  await test.start();
  await test.waitForInbox("verified inbox", (p) => inboxHas(p, channel) && inboxHas(p, dm));
  await test.stop();
  test.discord.refuseResume();
  const packets = test.discord.packets.length;
  await test.start();
  await test.page();
  const handshakes = await until("Resume refused, then Identify", () => {
    const ops = test.discord.packets.slice(packets).map(({ op }) => op).filter((op) => op === 2 || op === 6);
    return ops.includes(6) && ops.includes(2) ? ops : undefined;
  }, 10_000);
  assert.equal(handshakes[0], 6, "the object should try Resume first");
  const page = await until("usable after a new session", async () => {
    const p = await test.page();
    return inboxHas(p, channel) && inboxHas(p, dm) ? p : undefined;
  }, 10_000);
  assert.ok(page.items.length > 0);
  return `Resume refused, then ${handshakes.join(" → ")} (6 = Resume, 2 = Identify); inbox usable again`;
}
