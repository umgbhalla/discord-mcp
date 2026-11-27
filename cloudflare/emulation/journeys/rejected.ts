import assert from "node:assert/strict";
import { channel, dm } from "./fixture";
import { type Journey, inboxHas, until } from "./harness";

// HOSTS.md Q8: a rejected credential is a persisted halt. After Discord closes
// with 4004, neither a new request nor a recycled object reconnects.
export default async function rejected(test: Journey) {
  await test.start();
  await test.waitForInbox("verified inbox", (p) => inboxHas(p, channel) && inboxHas(p, dm));
  test.discord.rejectCredential();
  const halted = await until("reads report the rejected credential", async () => {
    const result = await test.call("discord_inbox");
    return result.isError && /credential_rejected: .*4004/.test(JSON.stringify(result)) ? result : undefined;
  });
  assert.ok(halted.isError);

  await test.stop();
  const checkpoint = test.discord.calls.length;
  await test.start();
  const after = await test.call("discord_inbox");
  // Give a scheduled socket or alarm the chance to run.
  await Bun.sleep(1000);
  const calls = test.discord.calls.slice(checkpoint).map(({ method, path }) => `${method} ${path}`);
  assert.ok(after.isError && /credential_rejected/.test(JSON.stringify(after)), "the halt did not survive eviction");
  assert.equal(calls.length, 0, `a rejected credential reconnected after eviction: ${calls.join(", ")}`);
  return "4004 halted the object with credential_rejected; after eviction it still refused reads and made 0 upstream calls";
}
