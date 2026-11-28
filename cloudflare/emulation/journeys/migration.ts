import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { channel, dm } from "./fixture";
import { type Journey, inboxHas, until } from "./harness";

type Row = { value: number };
const store = new URL("../../../crates/discord-client/src/inbox/store/", import.meta.url);

/** The SQL string literals of one `const NAME` in the Rust schema module. */
export async function statements(name: string): Promise<string[]> {
  const source = await readFile(new URL("schema.rs", store), "utf8");
  const start = source.indexOf(`const ${name}:`);
  assert.ok(start >= 0, `schema.rs has no ${name}`);
  const end = source.indexOf(";\n", start);
  return [...source.slice(start, end).matchAll(/"([^"]*)"/g)].map((m) => m[1]);
}

/** The newest schema version this build migrates to. */
export async function latest(): Promise<number> {
  const source = await readFile(new URL("migrate.rs", store), "utf8");
  return Math.max(...[...source.matchAll(/\((\d+), schema::V\d+\)/g)].map((m) => Number(m[1])));
}

// BUILD.md delivery order 2: old databases open after migration. The object's
// real DO database is rebuilt offline as a populated schema-1 store, then the
// current Worker reopens it.
export default async function migration(test: Journey) {
  await test.start();
  await test.waitForInbox("object database created", (p) => inboxHas(p, channel) && inboxHas(p, dm));
  await test.stop();

  const marker = "00000000000000000600";
  {
    using db = await test.inboxDb(false);
    const objects = db.query<{ type: string; name: string }, []>(
      "SELECT type, name FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' AND name NOT LIKE '_cf_%' AND type IN ('table', 'view')",
    ).all();
    const meta = await statements("META");
    const v1 = await statements("V1");
    db.transaction(() => {
      for (const { type, name } of objects) db.run(`DROP ${type.toUpperCase()} IF EXISTS "${name}"`);
      for (const sql of [...meta, ...v1]) db.run(sql);
      db.run("INSERT INTO meta(key, value) VALUES ('schema_version', 1)");
      db.run("INSERT INTO owner VALUES ('00000000000000000001')");
      db.run("INSERT INTO message(channel_id, message_id, body, revision) VALUES (?, ?, '{}', 1)",
        [String(channel).padStart(20, "0"), marker]);
    })();
  }

  await test.start();
  await test.waitForInbox("migrated inbox verified", (p) => inboxHas(p, channel) && inboxHas(p, dm));
  await test.stop();
  const target = await latest();
  using db = await test.inboxDb();
  const version = db.query<Row, []>("SELECT value FROM meta WHERE key = 'schema_version'").get()?.value;
  assert.equal(version, target, "the schema-1 store did not migrate to the latest schema");
  assert.ok(db.query("SELECT 1 FROM message WHERE message_id = ?").get(marker),
    "migration lost the schema-1 message row");
  return `populated schema-1 store migrated to schema ${target}, kept its rows, and served a verified inbox`;
}
