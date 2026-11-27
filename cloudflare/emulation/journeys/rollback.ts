import assert from "node:assert/strict";
import { channel, privateText } from "./fixture";
import { type Journey, inboxHas, until } from "./harness";

type SchemaRow = { version: number };
type ContentRow = { body: string };

export default async function rollback(test: Journey) {
  await test.start();
  await test.waitForInbox("populated schema before simulated upgrade", (p) => inboxHas(p, channel, "501"));
  await test.stop();

  // Model a future writer's additive migration on the real DO database.
  // The binary reopened below is the older reader.
  let newer: number;
  {
    using db = await test.inboxDb(false);
    const schema = db.query<SchemaRow, []>("SELECT value AS version FROM meta WHERE key = 'schema_version'").get();
    assert.ok(schema, "populated inbox is missing its schema marker");
    newer = schema.version + 1;
    db.transaction(() => {
      db.run("CREATE TABLE journey_future_schema (marker TEXT NOT NULL)");
      db.run("INSERT INTO journey_future_schema VALUES ('future writer')");
      db.run("UPDATE meta SET value = ? WHERE key = 'schema_version'", [newer]);
    })();
  }

  await test.start();
  await until("explicit error or degraded state for newer schema", async () => {
    const result = await test.call("discord_inbox");
    assert.ok(!JSON.stringify(result).includes(privateText), "newer database content was exposed");
    const page = result.structuredContent;
    if (result.isError && JSON.stringify(result).match(/schema|migrat/i)) return true;
    if (page && "items" in page) {
      assert.deepEqual(page.items, [], "older reader returned rows from the newer database");
      if (["syncing", "stale"].includes(page.freshness) && /schema|migrat/i.test(page.error?.message ?? "")) return true;
    }
    return undefined;
  });

  await test.stop();
  using db = await test.inboxDb();
  assert.equal(db.query<SchemaRow, []>("SELECT value AS version FROM meta WHERE key = 'schema_version'").get()?.version, newer);
  assert.deepEqual(db.query("SELECT marker FROM journey_future_schema").get(), { marker: "future writer" });
  assert.ok(db.query<ContentRow, [string]>("SELECT body FROM message WHERE body LIKE ?")
    .get(`%${privateText}%`), "rollback lost existing data");
  return `older reader withheld all rows; schema ${newer} and existing data survived`;
}
