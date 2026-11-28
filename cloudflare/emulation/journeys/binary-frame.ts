import { channel, dm, message } from "./fixture";
import { type Journey, inboxHas, until } from "./harness";

// Register G15: a dispatch in a binary frame is applied. It used to arrive as
// zero bytes (workerd's default Blob binaryType), which ended the session.
export default async function binaryFrame(test: Journey) {
  await test.start();
  await test.waitForInbox("verified inbox", (p) => inboxHas(p, channel) && inboxHas(p, dm));
  // Control: the same shape as a text frame is applied.
  test.discord.dispatchText(3, "MESSAGE_CREATE", message(503, "as text"));
  await until("the text dispatch reached the inbox", async () => inboxHas(await test.page(), channel, "503") || undefined);
  test.discord.dispatchBinary(4, "MESSAGE_CREATE", message(504, "as binary"));
  await until("the binary dispatch reached the inbox", async () => inboxHas(await test.page(), channel, "504") || undefined);
  return "a MESSAGE_CREATE sent as a binary frame was applied (latest message 504, after a text control at 503)";
}
