import assert from "node:assert/strict";
import { type Journey } from "./harness";

// The 2026-11-28 incident: Discord closed every new session with 4000 and the
// object reconnected fast, a login burst that got the account flagged. A
// session that never became healthy is followed by 30 s without any new one,
// whatever requests arrive, and no more than 3 may start per 10 minutes.
export default async function sessionCap(test: Journey) {
  test.discord.dropEverySession();
  await test.start({ INBOX_TEST_RECOVERY_MS: "200" });
  const deadline = performance.now() + 8_000;
  while (performance.now() < deadline) {
    await test.call("discord_inbox");
    await Bun.sleep(300);
  }
  const upgrades = test.discord.calls.filter(({ path }) => path === "/gateway").length;
  // One session, then 30 s of spacing before the next attempt.
  assert.equal(upgrades, 1, `${upgrades} Gateway sessions in 8 s while every one was refused`);
  return `${upgrades} Gateway session in 8 s of requests every 300 ms with every session refused (30 s spacing, cap 3 per 10 min)`;
}
