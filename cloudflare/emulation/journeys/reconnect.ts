import assert from "node:assert/strict";
import { channel, dm } from "./fixture";
import { type Journey, inboxHas, ms, until } from "./harness";

// Register G46: op 7 inside the active window makes the object reconnect and
// Resume by itself, without waiting for a request or the recovery alarm.
export default async function reconnect(test: Journey) {
  await test.start();
  await test.waitForInbox("verified inbox", (p) => inboxHas(p, channel) && inboxHas(p, dm));
  const packets = test.discord.packets.length;
  const start = performance.now();
  test.discord.requestReconnect();
  // No MCP request from here on: only the object may reconnect.
  const resume = await until("Resume after op 7 with no request", () =>
    test.discord.packets.slice(packets).find(({ op }) => op === 6 || op === 2), 10_000);
  const took = ms(start);
  assert.equal(resume.op, 6, "op 7 should be followed by Resume, not Identify");
  assert.equal(resume.d?.seq, 2, "Resume must carry the last committed sequence");
  return `op 7 → Resume at seq 2 after ${took} ms with no client request`;
}
