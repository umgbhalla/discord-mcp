import assert from "node:assert/strict";
import { privateText } from "./fixture";
import { type Journey } from "./harness";

// H1: the object serves only the configured account. The fixture's READY
// names account 1; this installation is configured for account 2.
export default async function accountMismatch(test: Journey) {
  await test.start({ DISCORD_ACCOUNT_ID: "2" });
  let result;
  for (let i = 0; i < 50; i += 1) {
    result = await test.call("discord_inbox");
    if (result.isError) break;
    assert.ok(!JSON.stringify(result).includes(privateText), "served another account's content");
    await Bun.sleep(100);
  }
  assert.ok(result?.isError && /account_mismatch/.test(JSON.stringify(result)),
    `expected account_mismatch, got ${JSON.stringify(result).slice(0, 200)}`);
  assert.ok(!JSON.stringify(result).includes(privateText), "the refusal leaked content");
  return "a credential for account 1 under DISCORD_ACCOUNT_ID 2 was refused with account_mismatch and no rows";
}
