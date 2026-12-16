import assert from "node:assert/strict";
import test from "node:test";
import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdtempSync, rmSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("..", import.meta.url));
let chromium;
try {
  ({ chromium } = await import(
    new URL("../tester/node_modules/playwright/index.mjs", import.meta.url).href
  ));
} catch {}

const systemChrome = process.env.FACTORY_TEST_CHROME || [
  "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
  "/usr/bin/google-chrome",
  "/usr/bin/chromium",
].find(existsSync);

test(
  "dashboard polling refreshes report and pager while excluding inactive issues",
  { skip: chromium ? false : "install tester Playwright dependencies to run browser checks" },
  async () => {
    const factory = resolve(root, "target/debug/factory");
    const temp = mkdtempSync(join(tmpdir(), "factory-dashboard-live-"));
    const db = join(temp, "dashboard.sqlite3");
    execFileSync(factory, ["--db", db, "report"], { stdio: "ignore" });
    const { DatabaseSync } = await import("node:sqlite");
    const sqlite = new DatabaseSync(db);
    const insertIssue = sqlite.prepare(
      "INSERT INTO factory_issues(id,kind,area,code,state,evidence_ids,updated_at) " +
        "VALUES (?,?,?,?,?,?,?)"
    );
    const insertBoard = sqlite.prepare(
      "INSERT INTO swarm_board(run,origin,position,at,event,details) VALUES (?,?,?,?,?,?)"
    );
    const id = (n) => n.toString(16).padStart(64, "0");
    insertIssue.run(
      id(1), "product", "editor", "symptom-1", "needs-triage",
      '["evidence-1"]', "2026-01-01T00:00:00Z"
    );
    insertIssue.run(
      "f".repeat(64), "product", "editor", "retired-symptom", "inactive",
      '["evidence-2"]', "2026-01-01T00:00:00Z"
    );
    insertBoard.run("run-old", "harness", 1, "2026-01-01T00:00:00Z", "run_start", "{}");
    insertBoard.run("run-old", "harness", 2, "2026-01-01T00:00:01Z", "lane_done", "{}");

    const port = await new Promise((ok, fail) => {
      const socket = createServer();
      socket.on("error", fail);
      socket.listen(0, "127.0.0.1", () => {
        const value = socket.address().port;
        socket.close(() => ok(value));
      });
    });
    const server = spawn(factory, ["--db", db, "dashboard", "--port", String(port)], {
      stdio: ["ignore", "ignore", "pipe"],
    });
    let serverError = "";
    server.stderr.on("data", (chunk) => (serverError += chunk));
    let browser;
    const errors = [];
    try {
      const base = `http://127.0.0.1:${port}`;
      for (let attempt = 0; attempt < 100; attempt++) {
        try {
          const response = await fetch(`${base}/api/status`);
          if (response.ok) break;
        } catch {}
        if (attempt === 99) throw new Error(`dashboard did not start: ${serverError}`);
        await new Promise((resolve) => setTimeout(resolve, 50));
      }
      browser = await chromium.launch({
        headless: true,
        ...(systemChrome ? { executablePath: systemChrome } : {}),
      });
      const page = await browser.newPage();
      page.on("pageerror", (error) => errors.push(String(error)));
      // Simulate an older/independent server still sending inactive counts; the
      // client must not add them to the queue total either.
      await page.route("**/api/status*", async (route) => {
        const response = await route.fetch();
        const data = await response.json();
        data.issues.inactive = 99;
        await route.fulfill({ response, body: JSON.stringify(data) });
      });
      await page.goto(`${base}/`, { waitUntil: "load" });
      assert.equal((await page.locator("#kpi-queue").textContent()).trim(), "1");
      assert.equal(await page.locator("#issues-stack .ticket-card[data-kind]").count(), 1);
      assert.equal(await page.locator("#issues-pager a").count(), 0);
      assert.match(await page.locator("#processing-report-body").innerText(), /run-old/);

      for (let n = 2; n <= 51; n++) {
        insertIssue.run(
          id(n), "product", "editor", `symptom-${n}`, "needs-triage",
          `["evidence-${n}"]`, "2026-01-01T00:00:00Z"
        );
      }
      insertBoard.run("run-new", "harness", 1, "2026-01-02T00:00:00Z", "run_start", "{}");
      insertBoard.run("run-new", "harness", 2, "2026-01-02T00:00:01Z", "lane_done", "{}");
      insertBoard.run("run-new", "harness", 3, "2026-01-02T00:00:02Z", "verdict", '{"verdict":"passed"}');

      await page.waitForFunction(
        () => {
          const report = document.querySelector("#processing-report-body");
          const pager = document.querySelectorAll("#issues-pager a");
          const kpi = document.querySelector("#kpi-queue");
          return (
            report?.textContent.includes("run-new") &&
            pager.length === 1 &&
            kpi?.textContent.trim() === "51"
          );
        },
        null,
        { timeout: 12000 }
      );
      const report = await page.locator("#processing-report-body").innerText();
      assert.match(report, /run-new/);
      assert.doesNotMatch(report, /run-old|learned|passed/);
      assert.match(report, /3 件/);
      assert.equal(await page.locator("#issues-stack .ticket-card[data-kind]").count(), 50);
      assert.equal(await page.locator("#issues-pager a").textContent(), "次の50件 →");
      assert.equal(
        await page.locator("#issues-pager a").getAttribute("href"),
        `/?after=${id(50)}`
      );
      assert.deepEqual(errors, []);

      await page.locator("#issues-pager a").click();
      await page.waitForLoadState("load");
      assert.equal(await page.locator("#issues-stack .ticket-card[data-kind]").count(), 1);
      assert.equal(await page.locator("#issues-pager a").textContent(), "← 最初のページ");
    } finally {
      if (browser) await browser.close();
      if (server.exitCode === null) {
        const exited = new Promise((resolve) => server.once("exit", resolve));
        server.kill("SIGTERM");
        await Promise.race([exited, new Promise((resolve) => setTimeout(resolve, 2000))]);
        if (server.exitCode === null) {
          server.kill("SIGKILL");
          await exited;
        }
      }
      sqlite.close();
      rmSync(temp, { recursive: true, force: true });
    }
  }
);
