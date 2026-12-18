import assert from "node:assert/strict";
import test from "node:test";
import { execFileSync, spawn } from "node:child_process";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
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
  "approvals are separate from the agent chat, which delegates to configured sub-agents",
  { skip: chromium ? false : "install tester Playwright dependencies to run browser checks" },
  async () => {
    const factory = resolve(root, "target/debug/factory");
    const temp = mkdtempSync(join(tmpdir(), "factory-dialogue-live-"));
    const db = join(temp, "dialogue.sqlite3");
    const control = join(temp, "control");
    const requestLog = join(temp, "subagent-request.json");
    mkdirSync(control);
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

    const bridge = join(temp, "bridge.py");
    writeFileSync(
      bridge,
      [
        "#!/usr/bin/python3",
        "import json,sys",
        "request=json.load(sys.stdin)",
        `open(sys.argv[2], 'w', encoding='utf-8').write(json.dumps(request, ensure_ascii=False))`,
        "last=request['messages'][-1]['content']",
        "goal=request['context']['goal']['long_term_goal']",
        "reply='模擬GrokBotが「'+last+'」を受け取りました。会話'+str(len(request['messages']))+'件、確認待ち'+str(request['context']['pending_count'])+'件、目標「'+goal[:8]+'…」を参照しました。'",
        "print(json.dumps({'reply': reply}, ensure_ascii=False))",
        "",
      ].join("\n")
    );
    chmodSync(bridge, 0o700);
    const agents = join(temp, "agents.json");
    writeFileSync(
      agents,
      JSON.stringify({
        default: "grokbot",
        agents: [{ id: "grokbot", label: "GrokBot（模擬）", command: bridge, args: ["GrokBot", requestLog], timeout_secs: 10 }],
      })
    );

    const port = await new Promise((ok, fail) => {
      const socket = createServer();
      socket.on("error", fail);
      socket.listen(0, "127.0.0.1", () => {
        const value = socket.address().port;
        socket.close(() => ok(value));
      });
    });
    const server = spawn(
      factory,
      ["--db", db, "dashboard", "--port", String(port), "--control", control, "--agent-config", agents],
      { stdio: ["ignore", "ignore", "pipe"] }
    );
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
            if (state.approval?.items?.[0]?.id === pending) break;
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
      assert.equal(await page.locator(".hw-tab.is-active").getAttribute("data-tab"), "approval");
      assert.equal(await page.locator(".approval-card").count(), 1);
      assert.equal(await page.locator(".decision-card").count(), 0);
      assert.equal(await page.locator(".approve-button").count(), 1);

      // Approval lives outside the chat and requires a separate confirmation.
      await page.locator(".approve-button").click();
      await page.locator("#approval-dialog[open]").waitFor();
      assert.match(await page.locator("#approval-dialog").innerText(), /この候補を承認しますか/);
      assert.match(await page.locator("#approval-confirm-digest").innerText(), new RegExp(pending.slice(0, 16)));
      await page.locator("#approval-cancel-btn").click();
      assert.equal(await page.locator("#approval-dialog").evaluate((el) => el.open), false);
      assert.equal(existsSync(join(control, "approval")), false);
      await page.locator(".approve-button").click();
      await page.locator("#approval-dialog[open]").waitFor();
      await page.locator("#approval-confirm-btn").click();
      await page.waitForFunction(() => document.querySelectorAll(".approval-badge.is-sent").length === 1);
      assert.equal(readFileSync(join(control, "approval"), "utf8"), `${pending}\n`);
      assert.equal(
        sqlite.prepare("SELECT status FROM cycle_changes WHERE digest = ?").get(pending).status,
        "needs-approval"
      );
      assert.equal(
        sqlite.prepare("SELECT COUNT(*) AS n FROM dashboard_approvals WHERE digest = ?").get(pending).n,
        1
      );
      assert.equal(await page.locator(".approve-button").count(), 0);
      assert.match(await page.locator("#approval-stack").innerText(), /承認を渡しました/);
      await page.reload({ waitUntil: "load" });
      assert.equal(await page.locator(".approval-badge.is-sent").count(), 1);

      // The chat is an ordinary agent surface: no inline decision cards.
      const drawer = page.locator("#dialogue-drawer");
      const mascot = page.locator("#crt-mascot");
      const openChat = async () => {
        if (!(await drawer.evaluate((el) => el.open))) await mascot.click();
        await page.waitForFunction(() => document.querySelector("#dialogue-drawer")?.open === true);
      };
      await openChat();
      assert.equal(await drawer.evaluate((el) => el.matches(":modal")), false);
      assert.equal(await page.locator(".decision-card").count(), 0);
      assert.equal(await page.locator(".stance-btn").count(), 0);
      assert.equal(await page.locator("#dialogue-agent").inputValue(), "grokbot");
      assert.deepEqual(
        await page.locator("#dialogue-agent option").allTextContents(),
        ["Factory（ローカル）", "GrokBot（模擬）"]
      );
      assert.equal(await page.locator("#agent-context").evaluate((el) => el.open), false);
      assert.match(await page.locator("#goal-summary").innerText(), /直した不具合/);
      assert.equal(await page.locator(".pod-hint").innerText(), "対話をひらく");
      assert.equal(await page.locator(".crt-talk-hint").count(), 1);
      await page.locator(".brand-title").click();
      await page.waitForFunction(() => document.querySelector("#dialogue-drawer")?.open === false);
      await openChat();

      // Local Factory replies remain grounded and point approvals to their own tab.
      await page.locator("#dialogue-agent").selectOption("factory");
      await page.locator("#dialogue-input").fill("なぜ、この判断？");
      await page.locator("#dialogue-send").click();
      await page.waitForFunction(() => document.querySelectorAll("#dialogue-thread .message").length === 2);
      const localReply = await page.locator("#dialogue-thread .message").nth(1).locator(".msg-bubble").innerText();
      assert.match(localReply, /固定評価で改善 1 件/);
      assert.match(localReply, /「承認」タブ/);
      assert.equal(await page.locator("#dialogue-thread .message").nth(1).locator(".msg-avatar").innerText(), "F");

      // The mandate is still editable, now in a collapsed context strip.
      await page.locator("#agent-context > summary").click();
      await page.locator("#goal-edit-btn").click();
      await page.locator("#goal-dialog[open]").waitFor();
      await page.locator("#goal-input").fill("使う人が作業を失わないこと");
      await page.locator("#goal-why-input").fill("再発を止めるため");
      await page.locator("#goal-guardrails-input").fill("人の承認は変えない");
      await page.locator("#goal-save-btn").click();
      await page.waitForFunction(
        () => document.querySelector("#goal-text")?.textContent === "使う人が作業を失わないこと"
      );
      assert.equal(await page.locator("#goal-dialog").evaluate((el) => el.open), false);
      assert.match(await page.locator("#goal-origin").innerText(), /あなたが設定/);

      // A configured sub-agent receives bounded context and replies under its own name.
      await page.locator("#dialogue-agent").selectOption("grokbot");
      await page.locator("#dialogue-input").fill("下書きが消える件を調査して");
      await page.locator("#dialogue-send").click();
      await page.waitForFunction(
        () =>
          document.querySelectorAll("#dialogue-thread .message").length >= 4 &&
          !document.querySelector("#dialogue-thread .is-pending") &&
          document.querySelectorAll('.message[data-agent="grokbot"]').length === 1
      );
      const reply = await page.locator("#dialogue-thread .message").last().innerText();
      assert.match(reply, /GROKBOT/);
      assert.match(reply, /模擬GrokBotが「下書きが消える件を調査して」を受け取りました/);
      assert.match(reply, /確認待ち1件/);
      assert.equal(await page.locator("#dialogue-agent").inputValue(), "grokbot");
      const sent = JSON.parse(readFileSync(requestLog, "utf8"));
      assert.equal(sent.protocol, "factory-subagent-v1");
      assert.equal(sent.messages.length, 3);
      assert.equal(sent.context.goal.long_term_goal, "使う人が作業を失わないこと");
      assert.equal(sent.context.pending_count, 1);
      assert.equal(JSON.stringify(sent).includes(pending), false);

      await page.reload({ waitUntil: "load" });
      await openChat();
      assert.equal(await page.locator("#goal-text").textContent(), "使う人が作業を失わないこと");
      assert.equal(await page.locator('#dialogue-thread .message[data-agent="grokbot"]').count(), 1);
      assert.equal(await page.locator("#dialogue-thread .message").count(), 4);

      for (const width of [320, 390, 1024, 1440]) {
        await page.setViewportSize({ width, height: width <= 390 ? 844 : 800 });
        await page.waitForTimeout(300);
        const fit = await drawer.evaluate((el) => {
          const box = el.getBoundingClientRect();
          return {
            ok:
              document.body.scrollWidth <= window.innerWidth + 1 &&
              box.left >= 0 &&
              box.right <= window.innerWidth + 1,
            bodyScrollWidth: document.body.scrollWidth,
            innerWidth: window.innerWidth,
            drawer: [box.left, box.right],
          };
        });
        assert.ok(fit.ok, `dialogue drawer overflow at ${width}px: ${JSON.stringify(fit)}`);
      }

      await page.keyboard.press("Escape");
      await page.waitForFunction(() => document.querySelector("#dialogue-drawer")?.open === false);
      await page.waitForFunction(() => window.location.hash !== "#dialogue");
      await mascot.focus();
      await page.keyboard.press("Enter");
      await page.waitForFunction(() => document.querySelector("#dialogue-drawer")?.open === true);
      await mascot.click();
      await page.waitForFunction(() => document.querySelector("#dialogue-drawer")?.open === false);
      await openChat();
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
