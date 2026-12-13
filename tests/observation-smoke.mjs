// Actual Node product-route adapter -> actual Rust CLI -> fresh SQLite.
import { execFileSync, spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import assert from "node:assert/strict";
import { createObservationRoute, createLocalObservationSink, createLocalRuntimeObserver } from "../adapters/observation-node.mjs";

const root = mkdtempSync(join(tmpdir(), "factory-observation-"));
let daemon;
try {
  const binary = resolve(process.argv[2] ?? "target/debug/factory");
  const database = join(root, "factory.sqlite3");
  const manifest = resolve("fixtures/feedback.toml");
  const origin = "https://product.example";
  const handle = createObservationRoute({
    origin,
    authorize: (request, kind) =>
      request.headers.get("x-test-session") === "fixture" &&
      (kind === "feedback" || request.headers.get("x-test-opt-in") === "yes"),
    accept: createLocalObservationSink({ binary, database, manifest }),
  });
  const id = "12345678-1234-1234-1234-123456789abc";
  const send = async (data, optIn = false) => handle(new Request(origin + "/api/observation", {
    method: "POST",
    headers: { origin, "content-type": "application/json", "x-test-session": "fixture",
      "x-test-opt-in": optIn ? "yes" : "no" },
    body: JSON.stringify(data),
  }));
  const feedback = { kind: "feedback", id, port: "save", reason: "save-failed" };
  const interaction = { kind: "interaction", id, port: "save", code: "blocked-action" };
  assert.deepEqual(await (await send(feedback)).json(), { accepted: true, duplicate: false });
  assert.deepEqual(await (await send(feedback)).json(), { accepted: true, duplicate: true });
  assert.equal((await send(interaction)).status, 403);
  assert.equal((await send({ ...interaction, code: "typed-password" }, true)).status, 503);
  assert.equal((await send({ ...interaction, port: "unknown" }, true)).status, 503);
  assert.equal((await send({ ...interaction, payload: "not-an-allowed-field" }, true)).status, 503);
  assert.deepEqual(await (await send(interaction, true)).json(), { accepted: true, duplicate: false });
  assert.deepEqual(await (await send(interaction, true)).json(), { accepted: true, duplicate: true });
  const runs = join(root, "runs");
  mkdirSync(runs);
  daemon = spawn(binary, ["--db", database, "serve", "--poll-seconds", "1", "--runs", runs],
    { stdio: "ignore" });
  const waitForIssues = async size => {
    for (let i = 0; i < 50; i++) {
      const rows = JSON.parse(execFileSync(binary, ["--db", database, "issues"], { encoding: "utf8" }));
      if (rows.length === size) return rows;
      await new Promise(resolve => setTimeout(resolve, 100));
    }
    throw new Error("Factory did not reach the expected Issue count");
  };
  const original = await waitForIssues(1);
  assert.deepEqual(original.map(x => [x.kind, x.code, x.state]),
    [["product", "save-failed", "needs-triage"]]);
  // One signal alone is not actionable; a second reaches a separate investigation queue.
  const second = { ...interaction, id: "12345678-1234-1234-1234-123456789abd" };
  assert.deepEqual(await (await send(second, true)).json(), { accepted: true, duplicate: false });
  const classified = await waitForIssues(2);
  const friction = classified.find(x => x.kind === "friction");
  assert.equal(friction.code, "blocked-action");
  assert.equal(friction.state, "investigate");
  assert.equal(friction.evidence, 2);
  const runtime = createLocalRuntimeObserver({ binary, database, manifest });
  assert.equal((await send({ kind: "runtime", id, port: "save", code: "save-timeout" })).status, 422);
  assert.equal(await runtime({ id, port: "save", code: "secret-stack" }), false);
  assert.equal(await runtime({ id, port: "export", code: "save-timeout" }), false);
  assert.equal(await runtime({ id, port: "save", code: "save-timeout" }), true);
  assert.equal(await runtime({ id, port: "save", code: "save-timeout" }), true);
  assert.equal(await runtime({ id: second.id, port: "save", code: "save-timeout" }), true);
  const withRuntime = await waitForIssues(3);
  const event = withRuntime.find(x => x.code === "save-timeout");
  assert.equal(event.evidence, 2);
  assert(event.evidence_ids.every(x => x.startsWith("runtime-")));
  console.log("Node product route -> Rust observe -> SQLite: passed");
} finally {
  if (daemon) {
    const closed = new Promise(resolve => daemon.once("close", resolve));
    if (daemon.exitCode === null && daemon.signalCode === null) {
      daemon.kill();
      await closed;
    }
  }
  rmSync(root, { recursive: true, force: true });
}
