import assert from "node:assert/strict";
import { spawn, type ChildProcess } from "node:child_process";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { Database } from "bun:sqlite";
import { accountToken, mcpToken, startDiscordProxy } from "./fixture";

export const modernVersion = "2026-07-28";
export const versionKey = "io.modelcontextprotocol/protocolVersion";
export const clientInfo = { name: "worker-fixture-journeys", version: "1" };
export const ms = (start: number) => Math.round(performance.now() - start);

type Fields = Record<string, unknown>;
interface Item {
  id?: string;
  message?: { id: string; content?: string };
  channel_id?: string;
  latest_message_id?: string;
  preview?: string;
}
export interface Page {
  items: Item[];
  freshness: string;
  source: string;
  next_cursor?: string | null;
  error?: { code: string; message: string };
}
interface Tool {
  name: string;
  inputSchema: Fields;
  outputSchema: Fields;
  annotations: { readOnlyHint: boolean };
}
interface Reply {
  jsonrpc: string;
  id: number;
  error?: { code: number; message: string; data?: { supported?: string[] } };
  result?: {
    protocolVersion?: string;
    supportedVersions?: string[];
    tools?: Tool[];
    isError?: boolean;
    structuredContent?: Page | { error: string };
  };
}

export async function until<T>(
  label: string,
  probe: () => T | undefined | Promise<T | undefined>,
  timeout = 5_000,
): Promise<T> {
  const start = performance.now();
  do {
    const result = await probe();
    if (result !== undefined) return result;
    await Bun.sleep(35);
  } while (ms(start) < timeout);
  throw new Error(`timed out after ${ms(start)} ms waiting for ${label}`);
}

export async function runFixture<T>(
  upstream: URL,
  run: (context: Journey) => Promise<T>,
): Promise<T> {
  const directory = await mkdtemp(join(tmpdir(), "discord-worker-journey-"));
  const proxy = startDiscordProxy(upstream);
  const context = new Journey(directory, proxy);
  try {
    await context.prepare();
    const result = await run(context);
    proxy.assertPassive();
    return result;
  } finally {
    try {
      await context.stop();
    } finally {
      await proxy.stop();
      await rm(directory, { recursive: true, force: true });
    }
  }
}

export class Journey {
  readonly state: string;
  private readonly config: string;
  private child?: ChildProcess;
  private closed?: Promise<void>;
  private log = "";
  private url?: string;
  private requestId = 0;

  constructor(directory: string, readonly discord: ReturnType<typeof startDiscordProxy>) {
    this.state = join(directory, "state");
    this.config = join(directory, "wrangler.json");
  }

  async prepare() {
    const config = Bun.TOML.parse(await Bun.file("wrangler.toml").text()) as Fields;
    assert.equal(typeof config.main, "string", "Wrangler main entry point");
    config.main = resolve(String(config.main));
    delete config.build; // run.sh builds a single artifact for the whole suite.
    await Bun.write(this.config, JSON.stringify(config));
  }

  /** Extra `--var NAME:value` pairs for this start (fixture-only knobs). */
  async start(vars: Record<string, string> = {}) {
    assert.ok(!this.child, "Wrangler is already running");
    this.log = "";
    const child = spawn("npx", [
      "--yes", "wrangler@4.168.0", "dev", "--config", this.config, "--local",
      "--ip", "127.0.0.1", "--port", "0", "--inspector-port", "0",
      "--persist-to", this.state, "--show-interactive-dev-session=false",
      // Endpoint overrides are refused unless the fixture route is selected.
      "--var", "DISCORD_NETWORK_ROUTE:fixture",
      "--var", "INBOX_ENABLED:true", "--var", "DISCORD_ACCOUNT_ID:1",
      "--var", `DISCORD_TOKEN:${accountToken}`, "--var", `MCP_ACCESS_TOKEN:${mcpToken}`,
      "--var", `DISCORD_API_ORIGIN:http://127.0.0.1:${this.discord.port}/api/v9`,
      "--var", `DISCORD_GATEWAY_URL:ws://127.0.0.1:${this.discord.port}/gateway`,
      ...Object.entries(vars).flatMap(([name, value]) => ["--var", `${name}:${value}`]),
    ], { detached: true, stdio: ["ignore", "pipe", "pipe"] });
    this.child = child;
    this.closed = new Promise((done) => child.once("close", () => done()));
    const record = (chunk: Buffer) => { this.log = (this.log + chunk).slice(-12_000); };
    child.stdout?.on("data", record);
    child.stderr?.on("data", record);
    child.on("error", (error) => record(Buffer.from(String(error))));

    const port = await until("Wrangler readiness", () => {
      if (child.exitCode !== null || child.signalCode !== null || !child.pid) {
        throw new Error(`Wrangler exited before readiness\n${this.log}`);
      }
      return /Ready on http:\/\/127\.0\.0\.1:(\d+)/.exec(this.log)?.[1];
    }, 30_000).catch((error: Error) => {
      throw new Error(`${error.message}\n${this.log}`);
    });
    this.url = `http://127.0.0.1:${port}/mcp`;
  }

  async stop(signal: NodeJS.Signals = "SIGTERM") {
    const pid = this.child?.pid;
    const closed = this.closed;
    if (!pid || !closed) return;
    const kill = (how: NodeJS.Signals) => {
      try {
        process.kill(-pid, how);
      } catch (error) {
        if ((error as NodeJS.ErrnoException).code !== "ESRCH") throw error;
      }
    };
    kill(signal);
    let done = false;
    void closed.then(() => { done = true; });
    await until("Wrangler process group to close", () => done || undefined, 2_000)
      .catch(async () => {
        kill("SIGKILL");
        await until("Wrangler process group to exit after SIGKILL", () => done || undefined);
      });
    this.child = undefined;
    this.closed = undefined;
    this.url = undefined;
  }

  async rpc(method: string, params: Fields = {}, headers: Record<string, string> = {}) {
    assert.ok(this.url, "start Wrangler before calling MCP");
    const id = ++this.requestId;
    const response = await fetch(this.url, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Accept: "application/json, text/event-stream",
        Authorization: `Bearer ${mcpToken}`,
        ...headers,
      },
      body: JSON.stringify({ jsonrpc: "2.0", id, method, params }),
      signal: AbortSignal.timeout(4_000),
    });
    const text = await response.text();
    let body: Reply;
    try {
      body = JSON.parse(text);
    } catch {
      throw new Error(`${method}: HTTP ${response.status}, expected JSON-RPC, got ${text.slice(0, 300)}`);
    }
    assert.equal(body.jsonrpc, "2.0", method);
    assert.equal(body.id, id, method);
    return { status: response.status, body };
  }

  modern(method: string, params: Fields = {}, headers: Record<string, string> = {}, version = modernVersion) {
    return this.rpc(method, {
      ...params,
      _meta: {
        [versionKey]: version,
        "io.modelcontextprotocol/clientInfo": clientInfo,
        "io.modelcontextprotocol/clientCapabilities": {},
      },
    }, { "MCP-Protocol-Version": version, "Mcp-Method": method, ...headers });
  }

  async call(name: string, args: Fields = {}) {
    const reply = await this.rpc("tools/call", { name, arguments: args });
    assert.equal(reply.status, 200, name);
    assert.ok(reply.body.result, JSON.stringify(reply.body));
    return reply.body.result;
  }

  async page(name = "discord_inbox", args: Fields = {}): Promise<Page> {
    const { structuredContent: page, isError } = await this.call(name, args);
    assert.ok(!isError && page && "items" in page && Array.isArray(page.items),
      `${name} did not return a page: ${JSON.stringify(page)}`);
    return page;
  }

  async waitForInbox(label: string, predicate: (page: Page) => boolean) {
    return until(label, async () => {
      const page = await this.page();
      return predicate(page) ? page : undefined;
    });
  }

  async inboxDb(readonly = true) {
    assert.ok(!this.child, "inspect SQLite only while Wrangler is stopped");
    const files = await Array.fromAsync(new Bun.Glob("**/*.sqlite").scan({ cwd: this.state, absolute: true }));
    const matches: string[] = [];
    for (const file of files) {
      try {
        // SQLite may need to recreate WAL sidecars when an offline store opens.
        using db = new Database(file, { readwrite: true });
        if (db.query("SELECT 1 FROM sqlite_master WHERE name = 'meta' AND type = 'table'").get()) {
          matches.push(file);
        }
      } catch (error) {
        throw new Error(`cannot inspect ${file}: ${String(error)}`);
      }
    }
    assert.equal(matches.length, 1, `expected one populated inbox database in ${this.state}`);
    const db = new Database(matches[0], { readwrite: true });
    if (readonly) db.run("PRAGMA query_only = ON");
    return db;
  }
}

export const inboxHas = (page: Page, channel: string, latest?: string) =>
  page.freshness === "current" && page.items.some((item) =>
    item.channel_id === channel && (latest === undefined || item.latest_message_id === latest));

export const messageIds = (page: Page) => page.items.map((item) => item.message?.id ?? item.id);
