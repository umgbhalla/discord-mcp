import assert from "node:assert/strict";
import { channel, dm, historyPath } from "./fixture";
import { type Journey, inboxHas, ms, until } from "./harness";

const READS = 20;

// BUILD.md delivery order 2: verified warm reads make zero Discord calls while
// a backfill is queued. The history page is held open, so the backfill stays
// in flight for every read below.
export default async function warmRead(test: Journey) {
  test.discord.holdRest(historyPath);
  await test.start();
  await test.waitForInbox("verified inbox", (p) => inboxHas(p, channel) && inboxHas(p, dm));
  await until("a history backfill held in flight", () =>
    test.discord.calls.some(({ path }) => path === historyPath) || undefined);
  const checkpoint = test.discord.calls.length;
  const times: number[] = [];
  for (let i = 0; i < READS; i += 1) {
    const start = performance.now();
    const page = await test.page();
    times.push(ms(start));
    assert.ok(page.source === "cache" && inboxHas(page, channel) && inboxHas(page, dm),
      `warm read ${i + 1} lost its rows`);
  }
  const calls = test.discord.calls.slice(checkpoint).map(({ method, path }) => `${method} ${path}`);
  test.discord.releaseRest();
  times.sort((a, b) => a - b);
  const p50 = times[Math.floor(READS / 2)];
  const p95 = times[Math.ceil(READS * 0.95) - 1];
  const details = `${READS} warm reads with a backfill in flight: p50 ${p50} ms, p95 ${p95} ms; upstream: ${calls.join(", ") || "none"}`;
  assert.equal(calls.length, 0, details);
  return details;
}
