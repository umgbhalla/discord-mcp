import assert from "node:assert/strict";
import { channel, dm, privateText } from "./fixture";
import { type Journey, inboxHas } from "./harness";
import { latest, statements } from "./migration";

type Row = { value: number };
const marker = "00000000000000000600";

// H6 on the DO backend: an upgrade that fails partway leaves the old store
// exactly as it was (one transaction), refuses reads safely, and completes
// on the next start once the cause is gone.
export default async function interruptedUpgrade(test: Journey) {
  await test.start();
  await test.waitForInbox("object database created", (p) => inboxHas(p, channel) && inboxHas(p, dm));
  await test.stop();
  {
    using db = await test.inboxDb(false);
    const objects = db.query<{ type: string; name: string }, []>(
      "SELECT type, name FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' AND name NOT LIKE '_cf_%' AND type IN ('table', 'view')",
    ).all();
    const setup = [...(await statements("META")), ...(await statements("V1"))];
    db.transaction(() => {
      for (const { type, name } of objects) db.run(`DROP ${type.toUpperCase()} IF EXISTS "${name}"`);
      for (const sql of setup) db.run(sql);
      db.run("INSERT INTO meta(key, value) VALUES ('schema_version', 1)");
      db.run("INSERT INTO owner VALUES ('00000000000000000001')");
      db.run("INSERT INTO message(channel_id, message_id, body, revision) VALUES (?, ?, '{}', 1)",
        [channel.padStart(20, "0"), marker]);
      // V2 creates sync_checkpoint, then preload_job: this makes its second
      // statement fail after the first one ran.
      db.run("CREATE TABLE preload_job (obstacle TEXT)");
    })();
  }

  await test.start();
  const refused = await test.call("discord_inbox");
  assert.ok(!JSON.stringify(refused).includes(privateText), "a failed upgrade exposed content");
  const page = refused.structuredContent as { items?: unknown[] } | undefined;
  assert.ok(refused.isError || (page?.items?.length ?? 0) === 0, "a failed upgrade served rows");
  await test.stop();
  {
    using db = await test.inboxDb(false);
    assert.equal(db.query<Row, []>("SELECT value FROM meta WHERE key = 'schema_version'").get()?.value, 1,
      "a failed upgrade moved the schema version");
    assert.equal(db.query("SELECT 1 FROM sqlite_master WHERE name = 'sync_checkpoint'").get(), null,
      "a failed upgrade kept a partial migration");
    assert.ok(db.query("SELECT 1 FROM message WHERE message_id = ?").get(marker), "a failed upgrade lost data");
    db.run("DROP TABLE preload_job");
  }

  await test.start();
  await test.waitForInbox("upgrade completed on the next start", (p) => inboxHas(p, channel) && inboxHas(p, dm));
  await test.stop();
  const target = await latest();
  using db = await test.inboxDb();
  assert.equal(db.query<Row, []>("SELECT value FROM meta WHERE key = 'schema_version'").get()?.value, target);
  assert.ok(db.query("SELECT 1 FROM message WHERE message_id = ?").get(marker), "the completed upgrade lost data");
  return `a V2 statement failing partway left schema 1, no partial tables and all rows; reads refused; the next start migrated to ${target}`;
}
