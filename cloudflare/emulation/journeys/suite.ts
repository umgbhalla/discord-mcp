import { startSharedDiscord } from "./fixture";
import { ms, runFixture } from "./harness";
import coldStart from "./cold-start";
import restart from "./restart";
import rollback from "./rollback";
import eviction from "./eviction";
import protocol from "./protocol";
import revokedAccess from "./revoked-access";
import warmRead from "./warm-read";
import migration from "./migration";
import rejected from "./rejected";
import alarm from "./alarm";
import rateLimit from "./rate-limit";
import parity from "./parity";
import accountMismatch from "./account-mismatch";
import invalidSession from "./invalid-session";
import sharedMiss from "./shared-miss";
import activity from "./activity";
import activityRevoked from "./activity-revoked";
import interruptedUpgrade from "./interrupted-upgrade";
import restore from "./restore";
import binaryFrame from "./binary-frame";
import reconnect from "./reconnect";
import idleClose from "./idle-close";
import malformedFrame from "./malformed-frame";
import unreadSnapshot from "./unread-snapshot";
import sessionCap from "./session-cap";

const journeys = [
  ["cold-start", coldStart], ["restart", restart], ["rollback", rollback],
  ["eviction", eviction], ["protocol", protocol], ["revoked-access", revokedAccess],
  ["warm-read", warmRead], ["migration", migration], ["rejected", rejected],
  ["alarm", alarm], ["rate-limit", rateLimit], ["parity", parity],
  ["account-mismatch", accountMismatch], ["invalid-session", invalidSession], ["shared-miss", sharedMiss], ["activity", activity], ["activity-revoked", activityRevoked],
  ["interrupted-upgrade", interruptedUpgrade], ["restore", restore], ["binary-frame", binaryFrame], ["reconnect", reconnect], ["idle-close", idleClose], ["malformed-frame", malformedFrame], ["unread-snapshot", unreadSnapshot], ["session-cap", sessionCap],
] as const;
const names = process.argv.slice(2);
if (names.some((name) => !journeys.some(([id]) => id === name))) {
  throw new Error(`unknown journey; choose from ${journeys.map(([name]) => name).join(", ")}`);
}
const selected = journeys.filter(([name]) => names.length === 0 || names.includes(name));
const suiteStart = performance.now();
const fixture = await startSharedDiscord();
let passed = 0;
try {
  for (const [name, run] of selected) {
    const start = performance.now();
    try {
      const detail = await runFixture(fixture.url, run);
      passed += 1;
      console.log(`PASS ${name} (${ms(start)} ms) ${detail}`);
    } catch (error) {
      const detail = error instanceof Error ? error.message : String(error);
      console.log(`FAIL ${name} (${ms(start)} ms) ${detail.replace(/\s+/g, " ").trim()}`);
    }
  }
} finally {
  await fixture.stop(true);
}
console.log(`Suite time ${ms(suiteStart)} ms`);
console.log(`JOURNEYS ${passed}/${selected.length} PASS`);
process.exitCode = passed === selected.length ? 0 : 1;
