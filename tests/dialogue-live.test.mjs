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
  "dialogue discusses a pending decision, remembers alignment and edits the human mandate",
  { skip: chromium ? false : "install tester Playwright dependencies to run browser checks" },
  async () => {
    const factory = resolve(root, "target/debug/factory");
    const temp = mkdtempSync(join(tmpdir(), "factory-dialogue-live-"));
    const db = join(temp, "dialogue.sqlite3");
    execFileSync(factory, ["--db", db, "report"], { stdio: "ignore" });
    const { DatabaseSync } = await import("node:sqlite");
    const sqlite = new DatabaseSync(db);
    const pending = "a".repeat(64);
    const applied = "b".repeat(64);
    sqlite.exec(`
      CREATE TABLE cycle_changes (
        digest TEXT PRIMARY KEY, at INTEGER NOT NULL, target TEXT NOT NULL,
        slot TEXT NOT NULL, previous TEXT NOT NULL, proposed TEXT NOT NULL,
        evidence TEXT NOT NULL, assessment TEXT NOT NULL,
        status TEXT NOT NULL, reason TEXT NOT NULL
      );
    `);
    const insertChange = sqlite.prepare(
      "INSERT INTO cycle_changes VALUES (?,?,?,?,?,?,?,?,?,?)"
    );
    insertChange.run(
      pending, 100, "swarm", "editor/draft-lost", "frontend", "storage",
      "2434baa1923f3b6934246d05d50dab629d4400ebddfd6a14f621ff93b62cf6229",
      JSON.stringify({ attempts: 1, fixed: 1, regressions: 0 }),
      "needs-approval", "operator-review"
    );
    insertChange.run(
      applied, 90, "feedback", "reload", "continuous", "shadow",
      "probe-c311276c-bd73-46b7-a85d-a23fe0467f45",
      JSON.stringify({ attempts: 2, fixed: 2, regressions: 0 }),
      "allow", "automatic"
    );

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
    const base = `http://127.0.0.1:${port}`;
    try {
      for (let attempt = 0; attempt < 100; attempt++) {
        try {
          const response = await fetch(`${base}/api/status`);
          if (response.ok) {
            const state = await response.json();
            if (state.dialogue?.agenda?.length === 2) break;
          }
        } catch {}
        if (attempt === 99) throw new Error(`dashboard did not start: ${serverError}`);
        await new Promise((done) => setTimeout(done, 50));
      }

      browser = await chromium.launch({
        headless: true,
        ...(systemChrome ? { executablePath: systemChrome } : {}),
      });
      const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
      page.on("pageerror", (error) => errors.push(String(error)));
      page.on("console", (message) => {
        if (message.type() === "error") errors.push(message.text());
      });

      await page.goto(`${base}/`, { waitUntil: "load" });
      const drawer = page.locator("#dialogue-drawer");
      assert.equal(await drawer.evaluate((el) => el.open), false);
      assert.equal(await page.locator("#dialogue-open-btn").count(), 0);
      const mascot = page.locator("#crt-mascot");
      assert.equal(await mascot.isVisible(), true);
      assert.match(await mascot.getAttribute("aria-label"), /Factoryと対話/);
      assert.equal(await page.locator(".pod-hint").innerText(), "対話をひらく");
      assert.equal(await page.locator(".crt-talk-hint").count(), 1);
      await mascot.click();
      await page.waitForFunction(() => document.querySelector("#dialogue-drawer")?.open === true);
      assert.equal(await drawer.evaluate((el) => el.matches(":modal")), false);
      await page.locator(".brand-title").click();
      await page.waitForFunction(() => document.querySelector("#dialogue-drawer")?.open === false);
      await mascot.click();
      await page.waitForFunction(() => document.querySelector("#dialogue-drawer")?.open === true);
      assert.match(await page.locator("#goal-text").innerText(), /直した不具合/);
      assert.match(await page.locator("#goal-origin").innerText(), /初期方針/);
      assert.match(await page.locator(".decision-title").innerText(), /担当順/);
      assert.equal(await page.locator(".decision-status").innerText(), "確認待ち");
      assert.equal(await page.locator(".stance-btn").count(), 3);
      assert.equal(await page.locator("#dialogue-cta-count").isHidden(), false);

      await page.locator('.prompt-chip[data-prompt="なぜ、この判断？"]').click();
      await page.waitForFunction(() => document.querySelectorAll(".message").length === 2);
      const reply = await page.locator(".message").nth(1).locator(".msg-bubble").innerText();
      assert.match(reply, /固定評価で改善 1 件/);
      assert.match(reply, /人の確認待ち/);
      assert.doesNotMatch(reply, /「「/);
      assert.equal(await page.locator("#dialogue-status").innerText(), "応答を記録しました。");

      await page.reload({ waitUntil: "load" });
      await page.waitForFunction(() => document.querySelector("#dialogue-drawer")?.open === true);
      assert.equal(await page.locator(".message").count(), 2);
      assert.match(await page.locator(".message").nth(1).innerText(), /固定評価で改善 1 件/);

      await page.locator("#goal-edit-btn").click();
      await page.waitForFunction(() => document.querySelector("#goal-dialog")?.open === true);
      await page.locator("#goal-input").fill("使う人が作業を失わないこと");
      await page.locator("#goal-why-input").fill("再発を止めるため");
      await page.locator("#goal-guardrails-input").fill("人の承認は変えない");
      await page.locator("#goal-save-btn").click();
      await page.waitForFunction(
        () =>
          document.querySelector("#goal-text")?.textContent ===
          "使う人が作業を失わないこと"
      );
      assert.equal(await page.locator("#goal-dialog").evaluate((el) => el.open), false);
      assert.match(await page.locator("#goal-origin").innerText(), /あなたが設定/);
      assert.equal(await page.locator("#dialogue-status").innerText(), "長期目標を更新しました。");

      await page.locator('.stance-btn[data-choice="hold"]').click();
      await page.waitForFunction(
        () =>
          document.querySelector('.stance-btn[data-choice="hold"]')?.classList.contains("is-selected") === true
      );
      assert.match(await page.locator(".decision-saved").innerText(), /保留/);
      await page.reload({ waitUntil: "load" });
      await page.waitForFunction(() => document.querySelector("#dialogue-drawer")?.open === true);
      assert.equal(await page.locator("#goal-text").innerText(), "使う人が作業を失わないこと");
      assert.equal(
        await page.locator('.stance-btn[data-choice="hold"]').getAttribute("aria-pressed"),
        "true"
      );

      await page.locator('.stance-btn[data-choice="agree"]').click();
      await page.waitForFunction(
        () =>
          document.querySelector('.stance-btn[data-choice="agree"]')?.getAttribute("aria-pressed") === "true"
      );
      assert.match(await page.locator(".decision-saved").innerText(), /合意/);

      await page.locator('[data-agenda-step="1"]').click();
      await page.waitForFunction(
        () => document.querySelector(".decision-card")?.dataset.agendaId === "b".repeat(64)
      );
      assert.match(await page.locator(".decision-title").innerText(), /探索頻度/);
      assert.equal(await page.locator(".decision-status").innerText(), "適用済み");
      await page.locator('[data-agenda-step="-1"]').click();
      await page.waitForFunction(
        () => document.querySelector(".decision-card")?.dataset.agendaId === "a".repeat(64)
      );

      // The record is a stance, not an approval. The change stays pending and
      // no control-directory approval file is created beside the DB.
      const row = sqlite
        .prepare("SELECT status FROM cycle_changes WHERE digest = ?")
        .get(pending);
      assert.equal(row.status, "needs-approval");
      assert.equal(existsSync(join(temp, "approval")), false);
      const state = await fetch(`${base}/api/status`).then((res) => res.json());
      assert.equal(state.dialogue.alignments[0].choice, "agree");
      assert.equal(state.dialogue.goal.origin, "human");

      for (const width of [320, 390, 1024, 1440]) {
        await page.setViewportSize({ width, height: width <= 390 ? 844 : 800 });
        const fits = await page.locator("#dialogue-drawer").evaluate((el) => {
          const box = el.getBoundingClientRect();
          return (
            document.body.scrollWidth <= window.innerWidth + 1 &&
            box.left >= 0 &&
            box.right <= window.innerWidth + 1
          );
        });
        assert.ok(fits, `dialogue drawer overflow at ${width}px`);
      }

      await page.keyboard.press("Escape");
      await page.waitForFunction(() => document.querySelector("#dialogue-drawer")?.open === false);
      await page.waitForFunction(() => window.location.hash !== "#dialogue");
      await mascot.focus();
      await page.keyboard.press("Enter");
      await page.waitForFunction(() => document.querySelector("#dialogue-drawer")?.open === true);
      await mascot.click();
      await page.waitForFunction(() => document.querySelector("#dialogue-drawer")?.open === false);
      await mascot.click();
      await page.waitForFunction(() => document.querySelector("#dialogue-drawer")?.open === true);
      await page.locator("#dialogue-close-btn").click();
      assert.deepEqual(errors, []);
    } finally {
      if (browser) await browser.close();
      if (server.exitCode === null) {
        const exited = new Promise((resolveExit) => server.once("exit", resolveExit));
        server.kill("SIGTERM");
        await Promise.race([exited, new Promise((done) => setTimeout(done, 2000))]);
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
