(() => {
  const SVG_NS = "http://www.w3.org/2000/svg";
  const CHEERS = ["ヨシ!", "確認中!", "おまかせ!"];

  const state = {
    tab: document.documentElement.dataset.lan === "true" ? "rsi" : "issues",
    filter: "all",
    query: "",
    simMode: "after", // "before" (exact-v1) vs "after" (timeout-alias-v2)
    autoRefresh: true,
    animEnabled: !window.matchMedia("(prefers-reduced-motion: reduce)").matches,
    pollTimer: null,
    loading: false,
    cheerIdx: 0,
    happyTimer: null,
  };

  const root = document.documentElement;
  const isLan = root.dataset.lan === "true";
  const afterCursor = root.dataset.after || "";
  const $ = (id) => document.getElementById(id);

  function formatUtcShort(ts) {
    if (typeof ts !== "number" || !Number.isFinite(ts)) return "未記録";
    const d = new Date(ts * 1000);
    if (Number.isNaN(d.getTime())) return "未記録";
    return d.toISOString().slice(11, 19) + "Z";
  }

  function formatUtcFull(ts) {
    if (typeof ts !== "number" || !Number.isFinite(ts)) return "未記録";
    const d = new Date(ts * 1000);
    if (Number.isNaN(d.getTime())) return "未記録";
    return d.toISOString().replace("T", " ").slice(0, 19) + "Z";
  }

  function formatEventClock(iso) {
    if (typeof iso !== "string" || !iso) return "—";
    const match = iso.match(/T(\d{2}:\d{2}:\d{2})/);
    return match ? match[1] : iso;
  }

  function activeIssueCount(issues) {
    if (!issues || typeof issues !== "object") return 0;
    return Object.entries(issues).reduce(
      (total, [state, count]) =>
        total + (state === "inactive" || typeof count !== "number" ? 0 : count),
      0
    );
  }

  function badgeClassForState(value) {
    if (value === "needs-triage") return "state-badge triage";
    if (value === "investigate") return "state-badge investigate";
    if (
      value === "prioritized-backlog" ||
      value === "passed" ||
      value === "planned"
    )
      return "state-badge backlog";
    if (value === "failed" || value === "missing-seats")
      return "state-badge failed";
    return "state-badge";
  }

  function reactMascot(text, happy = true) {
    const say = $("mascot-say");
    if (say) say.textContent = text;
    const screen = $("crt-mascot");
    if (!screen) return;
    if (happy) {
      screen.classList.remove("is-hopping");
      void screen.getBoundingClientRect();
      screen.classList.add("is-hopping", "is-happy");
      if (state.happyTimer !== null) clearTimeout(state.happyTimer);
      state.happyTimer = setTimeout(() => {
        screen.classList.remove("is-happy", "is-hopping");
      }, 1150);
    }
  }

  function switchTab(tabName) {
    if (isLan && (tabName === "issues" || tabName === "swarm")) {
      tabName = "rsi";
    }
    state.tab = tabName;
    for (const btn of document.querySelectorAll(".hw-tab[data-tab]")) {
      const active = btn.dataset.tab === tabName;
      btn.classList.toggle("is-active", active);
      btn.setAttribute("aria-selected", active ? "true" : "false");
    }
    for (const pane of document.querySelectorAll(".inspector-pane[data-pane]")) {
      pane.classList.toggle("is-active", pane.dataset.pane === tabName);
    }
  }

  function setFilter(nextFilter) {
    state.filter = nextFilter;
    for (const btn of document.querySelectorAll(".filter-chip[data-filter]")) {
      const active = btn.dataset.filter === nextFilter;
      btn.classList.toggle("active", active);
      btn.setAttribute("aria-selected", active ? "true" : "false");
    }
    applyIssueFilter();
  }

  function applyIssueFilter() {
    const stack = $("issues-stack");
    if (!stack) return;
    const cards = Array.from(stack.querySelectorAll(".ticket-card[data-kind]"));
    const q = state.query.trim().toLowerCase();
    let visible = 0;

    for (const card of cards) {
      const kind = card.dataset.kind || "";
      const haystack = (card.dataset.search || "").toLowerCase();
      const show =
        (state.filter === "all" || kind === state.filter) &&
        (!q || haystack.includes(q));
      card.classList.toggle("hidden-row", !show);
      if (show) visible += 1;
    }

    const empty = $("issues-filter-empty");
    if (empty) {
      empty.classList.toggle("hidden-row", cards.length === 0 || visible > 0);
    }

    const tabCount = $("issues-count");
    if (tabCount && cards.length > 0) {
      tabCount.textContent =
        visible === cards.length ? String(cards.length) : `${visible}/${cards.length}`;
    }
  }

  function applySimMode(mode, triggeredByUser = false) {
    state.simMode = mode;
    const isAfter = mode === "after";

    const pillBefore = $("sim-pill-before");
    const pillAfter = $("sim-pill-after");
    if (pillBefore) {
      pillBefore.setAttribute("fill", isAfter ? "#261f42" : "#ff4d1a");
    }
    if (pillAfter) {
      pillAfter.setAttribute("fill", isAfter ? "#c4ff2e" : "#261f42");
    }
    const txtBefore = $("sim-txt-before");
    const txtAfter = $("sim-txt-after");
    if (txtBefore) txtBefore.setAttribute("fill", isAfter ? "#b8b0d6" : "#ffffff");
    if (txtAfter) txtAfter.setAttribute("fill", isAfter ? "#111316" : "#b8b0d6");

    const hanko = $("lab-hanko");
    const hankoRect = hanko && hanko.querySelector("rect");
    const hankoText = $("lab-hanko-text");
    if (hanko && hankoRect && hankoText) {
      hankoText.textContent = isAfter ? "改善OK!" : "見逃し2";
      hankoRect.setAttribute("stroke", isAfter ? "#c4ff2e" : "#ff4d1a");
      hankoRect.setAttribute(
        "fill",
        isAfter ? "rgba(196,255,46,0.14)" : "rgba(255,77,26,0.18)"
      );
      hankoText.setAttribute("fill", isAfter ? "#c4ff2e" : "#ff4d1a");
      if (triggeredByUser) {
        hanko.classList.remove("is-pop");
        void hanko.getBoundingClientRect();
        hanko.classList.add("is-pop");
      }
    }

    // Update SVG specimen chips inside LAB-B
    for (const chip of document.querySelectorAll("[data-sim-fixed='true']")) {
      const rect = chip.querySelector("rect");
      const text = chip.querySelector("text");
      const name = chip.dataset.caseName || "";
      if (rect && text) {
        if (isAfter) {
          rect.setAttribute("fill", "rgba(196,255,46,0.18)");
          rect.setAttribute("stroke", "#c4ff2e");
          text.setAttribute("fill", "#d9ff70");
          text.textContent = `✓ ${name} 改善`;
        } else {
          rect.setAttribute("fill", "rgba(255,77,26,0.22)");
          rect.setAttribute("stroke", "#ff4d1a");
          text.setAttribute("fill", "#ff9a7a");
          text.textContent = `✕ ${name} 見逃し`;
        }
      }
    }

    // Update Right-Rail RSI Diff cards
    for (const pill of document.querySelectorAll(".rsi-pill[data-sim-fixed='true']")) {
      if (isAfter) {
        pill.className = "rsi-pill fixed";
        pill.textContent = "✓ 改善!";
      } else {
        pill.className = "rsi-pill missed";
        pill.textContent = "✕ 見逃し";
      }
    }

    if (triggeredByUser) {
      reactMascot(isAfter ? "改善キター!" : "見逃し2件!", true);
    }
  }

  function makeSvgIcon(cls, paths) {
    const svg = document.createElementNS(SVG_NS, "svg");
    svg.setAttribute("viewBox", "0 0 24 24");
    svg.setAttribute("fill", "none");
    svg.setAttribute("stroke", "currentColor");
    svg.setAttribute("stroke-width", "2");
    svg.setAttribute("stroke-linecap", "round");
    svg.setAttribute("stroke-linejoin", "round");
    svg.setAttribute("aria-hidden", "true");
    svg.setAttribute("class", cls);
    for (const [tag, attrs] of paths) {
      const el = document.createElementNS(SVG_NS, tag);
      for (const [k, v] of Object.entries(attrs)) el.setAttribute(k, v);
      svg.appendChild(el);
    }
    return svg;
  }

  function makeKindIcon(kind) {
    if (kind === "friction") {
      return makeSvgIcon("kind-icon friction", [
        ["path", { d: "M12 11V4a1.5 1.5 0 0 1 3 0v6" }],
        ["path", { d: "M15 9.5a1.5 1.5 0 0 1 3 0V14a6 6 0 0 1-12 0v-2a1.5 1.5 0 0 1 3 0" }],
        ["path", { d: "M9 12V7.5a1.5 1.5 0 0 1 3 0V11" }],
      ]);
    }
    return makeSvgIcon("kind-icon", [
      ["path", { d: "m8 2 1.9 1.9M14.1 3.9 16 2" }],
      ["rect", { x: "7", y: "7", width: "10", height: "12", rx: "5" }],
      ["path", { d: "M4 13h3m10 0h3M5 9l2.5 1.5M19 9l-2.5 1.5M5 17l2.5-1.5M19 17l-2.5-1.5" }],
    ]);
  }

  function updateIntakeManifold(ports) {
    if (isLan) return;
    const entries = Object.entries(ports || {}).sort(
      (a, b) => Number(b[1]) - Number(a[1]) || a[0].localeCompare(b[0])
    );
    for (const idx of [0, 1, 2]) {
      const nameEl = $(`port-name-${idx}`);
      const countEl = $(`port-count-${idx}`);
      if (!nameEl || !countEl) continue;
      if (idx < entries.length) {
        const [port, count] = entries[idx];
        nameEl.textContent = port;
        countEl.textContent = String(count);
      } else {
        nameEl.textContent = idx === 0 && entries.length === 0 ? "報告なし" : "—";
        countEl.textContent = "0";
      }
    }
  }

  function updateBeltCapsules(items) {
    if (isLan) return;
    const list = Array.isArray(items) ? items : [];
    for (let i = 0; i < 3; i += 1) {
      const el = $(`capsule-label-${i}`);
      if (!el) continue;
      const code = list[i] && typeof list[i].code === "string" ? list[i].code : "—";
      el.textContent = code.length > 15 ? code.slice(0, 14) + "…" : code;
    }
  }

  function renderIssues(items) {
    const stack = $("issues-stack");
    if (!stack) return;
    stack.replaceChildren();
    const list = Array.isArray(items) ? items : [];
    const counter = $("issues-count");
    if (counter) counter.textContent = String(list.length);

    if (list.length === 0) {
      const empty = document.createElement("div");
      empty.className = "empty-card";
      empty.textContent = "表示できる Issue はありません";
      stack.appendChild(empty);
      return;
    }

    for (const item of list) {
      const kind = typeof item.kind === "string" ? item.kind : "product";
      const area = typeof item.area === "string" ? item.area : "—";
      const code = typeof item.code === "string" ? item.code : "—";
      const st = typeof item.state === "string" ? item.state : "—";
      const evIds = Array.isArray(item.evidence_ids) ? item.evidence_ids : [];

      const card = document.createElement("article");
      card.className = "ticket-card";
      card.dataset.kind = kind;
      card.dataset.search = `${area} ${code} ${st} ${evIds.join(" ")}`;

      const top = document.createElement("div");
      top.className = "ticket-top";

      const idWrap = document.createElement("div");
      idWrap.className = "ticket-id";
      idWrap.appendChild(makeKindIcon(kind));

      const textBox = document.createElement("div");
      const areaEl = document.createElement("div");
      areaEl.className = "ticket-area";
      areaEl.textContent = area;
      const codeEl = document.createElement("div");
      codeEl.className = "ticket-code";
      codeEl.textContent = code;
      textBox.append(areaEl, codeEl);
      idWrap.appendChild(textBox);

      const badge = document.createElement("span");
      badge.className = badgeClassForState(st);
      badge.textContent = st;

      top.append(idWrap, badge);

      const evWrap = document.createElement("div");
      evWrap.className = "ticket-ev";
      const evLabel = document.createElement("span");
      evLabel.className = "ev-label";
      evLabel.textContent = "根拠イベント";
      evWrap.appendChild(evLabel);

      if (evIds.length === 0) {
        const dash = document.createElement("span");
        dash.className = "evidence-more";
        dash.textContent = "—";
        evWrap.appendChild(dash);
      } else {
        for (const eid of evIds.slice(0, 2)) {
          const chip = document.createElement("code");
          chip.className = "evidence-chip";
          const label = String(eid);
          chip.title = label;
          chip.textContent = label;
          evWrap.appendChild(chip);
        }
        if (evIds.length > 2) {
          const more = document.createElement("span");
          more.className = "evidence-more";
          more.title = evIds.join(", ");
          more.textContent = `+${evIds.length - 2}`;
          evWrap.appendChild(more);
        }
      }

      card.append(top, evWrap);
      stack.appendChild(card);
    }

    const emptyFilter = document.createElement("div");
    emptyFilter.id = "issues-filter-empty";
    emptyFilter.className = "empty-card hidden-row";
    emptyFilter.textContent = "条件に一致する Issue はありません";
    stack.appendChild(emptyFilter);

    applyIssueFilter();
  }

  function renderEvents(events) {
    const stack = $("events-stack");
    const list = Array.isArray(events) ? events : [];
    const counter = $("events-count");
    if (counter) counter.textContent = String(list.length);

    const ticker = $("latest-ticker");
    if (ticker) {
      if (list.length > 0) {
        const latest = list[0];
        const verdict = latest.verdict || latest.status || "";
        ticker.textContent = `${formatEventClock(latest.at)} ${latest.run || ""} ${latest.event || ""}${verdict ? ` [${verdict}]` : ""}`;
      } else {
        ticker.textContent = "ボードイベント待機中";
      }
    }

    if (!stack) return;
    stack.replaceChildren();

    if (list.length === 0) {
      const empty = document.createElement("div");
      empty.className = "empty-card";
      empty.textContent = "ボードイベントなし";
      stack.appendChild(empty);
      return;
    }

    for (const ev of list) {
      const card = document.createElement("article");
      card.className = "ticket-card";

      const top = document.createElement("div");
      top.className = "ticket-top";

      const left = document.createElement("div");
      const meta = document.createElement("div");
      meta.className = "ticket-area";
      meta.textContent = `${formatEventClock(ev.at)} · ${ev.run || "—"}`;
      const name = document.createElement("div");
      name.className = "ticket-code";
      name.textContent = ev.event || "—";
      left.append(meta, name);

      const verdict =
        typeof ev.verdict === "string"
          ? ev.verdict
          : typeof ev.status === "string"
          ? ev.status
          : "";
      const badge = document.createElement("span");
      badge.className = verdict ? badgeClassForState(verdict) : "state-badge";
      badge.textContent = verdict || "—";

      top.append(left, badge);
      card.appendChild(top);
      stack.appendChild(card);
    }
  }

  function renderProcessingReport(report) {
    const body = $("processing-report-body");
    if (!body) return;
    const make = (tag, className, text) => {
      const el = document.createElement(tag);
      if (className) el.className = className;
      if (text !== undefined) el.textContent = text;
      return el;
    };
    body.replaceChildren();
    if (!report || typeof report !== "object") {
      body.appendChild(make("p", "report-empty", "まだ処理記録がありません"));
      return;
    }

    const grid = make("dl", "report-grid");
    const addRow = (label, value, wide = false) => {
      const row = make("div", wide ? "report-wide" : "");
      row.append(make("dt", "", label), value);
      grid.appendChild(row);
    };
    const addValue = (label, value) => {
      const dd = make("dd");
      dd.appendChild(value);
      addRow(label, dd);
    };
    addValue("Run ID", make("code", "", String(report.run ?? "—")));
    addValue("開始・初回記録", make("time", "", String(report.started_at ?? "—")));
    const total = make("dd");
    total.append(
      make("strong", "", String(report.event_total ?? 0)),
      document.createTextNode(" 件")
    );
    addRow("イベント総数", total);

    const last = make("dd");
    last.append(
      make("code", "", String(report.last_event ?? "—")),
      document.createTextNode(" "),
      make("time", "", String(report.last_at ?? "—"))
    );
    addRow("最後に取り込んだイベント", last);

    const counts = make("dd");
    const list = make("ul", "report-counts");
    for (const item of Array.isArray(report.event_counts) ? report.event_counts : []) {
      if (!Array.isArray(item) || item.length < 2) continue;
      const li = make("li");
      li.append(
        make("code", "", String(item[0])),
        document.createTextNode(` ${item[1]}`)
      );
      list.appendChild(li);
    }
    counts.appendChild(list);
    addRow("イベント別件数", counts, true);
    body.appendChild(grid);
  }

  function updatePager(next) {
    const pager = $("issues-pager");
    if (!pager) return;
    const link = (href, label) => {
      const a = document.createElement("a");
      a.href = href;
      a.textContent = label;
      pager.appendChild(a);
    };
    pager.replaceChildren();
    if (afterCursor) link("/", "← 最初のページ");
    if (typeof next === "string" && next) {
      link(`/?after=${encodeURIComponent(next)}`, "次の50件 →");
    }
  }

  function renderBoard(board) {
    const panel = $("cycle-board");
    if (!panel) return;
    panel.hidden = !board;
    if (!board) return;

    const departments = { engineering: "開発", testing: "テスト", feedback: "フィードバック" };
    const states = { open: "募集中", claimed: "予約済", running: "実行中", waiting: "承認待ち" };
    const actions = {
      posted: "掲載", claimed: "予約", released: "予約解除", expired: "期限切れ",
      started: "開始", waiting: "承認待ち", finished: "終了", ineligible: "担当変更",
      withdrawn: "取下げ", handoff: "引き継ぎ",
    };
    const make = (tag, text) => {
      const el = document.createElement(tag);
      el.textContent = text;
      return el;
    };
    const counts = $("board-counts");
    const totals = { open: 0, claimed: 0, running: 0, waiting: 0 };
    counts.replaceChildren();
    for (const [dept, label] of Object.entries(departments)) {
      const row = document.createElement("tr");
      const name = make("th", label);
      name.scope = "row";
      row.append(name);
      for (const status of Object.keys(states)) {
        const n = board.departments[dept][status];
        const cell = make("td", n);
        cell.dataset.state = status;
        if (n) cell.className = "has-work";
        totals[status] += n;
        row.append(cell);
      }
      counts.append(row);
    }
    $("board-total").textContent = `未完了 ${board.total} 件`;
    $("events-count").textContent = String(board.total);
    $("swarm-label").textContent = "掲示板・未完了";
    $("kpi-swarm").textContent = String(board.total);
    $("sub-wo").textContent = `募集 ${totals.open}`;
    $("sub-verified").textContent = `実行 ${totals.running}`;
    $("sub-err").textContent = `予約 ${totals.claimed} · 承認待 ${totals.waiting}`;
    $("sub-err").setAttribute("fill", totals.waiting ? "#932400" : "#4a515c");
    const targets = { feedback: "探索", swarm: "担当", topology: "組織", factory: "Factory", runtime: "実行基盤" };
    const pending = Object.keys(targets)
      .filter((target) => board.approvals[target] > 0)
      .map((target) => `${targets[target]} ${board.approvals[target]}件`);
    $("board-approvals").hidden = !pending.length;
    $("board-approvals").textContent = `自己改善の承認待ち　${pending.join(" · ")}`;

    const active = $("board-active");
    active.replaceChildren();
    $("board-active-heading").hidden = !board.total;
    $("board-active-heading").textContent = board.total > board.active.length
      ? `未完了の作業（最新${board.active.length}件）` : "未完了の作業";
    for (const job of board.active) {
      const row = document.createElement("li");
      const meta = document.createElement("div");
      const title = `${departments[job.department]} · ${job.owner || "未割当"}`;
      const id = `#${job.id || "—"} · ${job.attempt}回目`;
      const expires = job.state === "claimed" ? ` · 期限 ${formatUtcShort(job.expires_at)}` : "";
      meta.append(make("strong", title));
      if (job.issue) meta.append(make("small", job.issue));
      meta.append(make("small", id + expires));
      const badge = make("span", states[job.state]);
      badge.dataset.state = job.state;
      row.append(meta, badge);
      active.append(row);
    }
    const events = $("board-events");
    events.replaceChildren();
    for (const event of board.recent) {
      const row = document.createElement("li");
      const time = make("time", formatUtcShort(event.at));
      time.title = formatUtcFull(event.at);
      const agent = event.owner ? ` · ${event.owner}` : "";
      const label = `${departments[event.department]}${agent}`;
      const meta = document.createElement("div");
      meta.append(make("strong", label), make("small", `#${event.id || "—"}`));
      row.append(time, meta, make("span", actions[event.event]));
      events.append(row);
    }
    if (!board.recent.length) events.append(make("li", "まだ記録がありません"));
    const last = board.recent[0];
    $("latest-ticker").textContent = last
      ? `${formatUtcShort(last.at)} ${departments[last.department]} · ${last.owner || "—"} · ${actions[last.event]}`
      : "掲示板の更新待ち";
  }

  function renderCycle(cycle) {
    const strip = $("cycle-status");
    if (!strip) return;
    const labels = {
      running: "実行中", idle: "待機中", paused: "一時停止", blocked: "採用見送り", error: "エラー",
    };
    if (!cycle || !Object.hasOwn(labels, cycle.state)) {
      strip.hidden = true;
      return;
    }
    strip.dataset.state = cycle.state;
    $("cycle-state").textContent = labels[cycle.state];
    $("cycle-at").textContent = `最終記録 ${formatUtcFull(cycle.at)}`;
    $("cycle-point").textContent = cycle.point || "—";
    $("cycle-permit").textContent = cycle.permitted == null ? "記録なし" : cycle.permitted ? "許可" : "停止";
    for (const field of strip.querySelectorAll("[data-cycle]")) {
      field.textContent = String(cycle[field.dataset.cycle] ?? "—");
    }
    strip.hidden = false;
  }

  function applySnapshot(s) {
    const hb = s.heartbeat;
    const statusChip = $("health-rack");
    const statusLabel = $("health-label");
    if (statusChip && statusLabel) {
      let cls = "wait";
      let text = "起動待ち";
      if (typeof hb === "number") {
        const age = Date.now() / 1000 - hb;
        if (age >= 0 && age <= 30) {
          cls = "live";
          text = s.cycle ? "記録更新" : "常駐中";
        } else {
          cls = "stale";
          text = "更新停止の可能性";
        }
      }
      statusChip.className = `status-chip ${cls}`;
      statusLabel.textContent = text;
    }

    const hbTime = $("heartbeat-time");
    if (hbTime) {
      hbTime.textContent = formatUtcShort(hb);
      hbTime.title = formatUtcFull(hb);
    }

    const policyVal = s.policy || "—";
    const policyEl = $("active-policy");
    if (policyEl) policyEl.textContent = policyVal;
    const sorterRule = $("sorter-policy");
    if (sorterRule) sorterRule.textContent = policyVal;

    const kpiIntake = $("kpi-intake");
    if (kpiIntake) kpiIntake.textContent = String(s.feedback_total ?? 0);

    const issuesMap = s.issues || {};
    const needsTriage = Number(issuesMap["needs-triage"] || 0);
    const investigate = Number(issuesMap["investigate"] || 0);
    const openTotal = activeIssueCount(issuesMap);
    const kpiQueue = $("kpi-queue");
    if (kpiQueue) kpiQueue.textContent = String(openTotal);
    const subTriage = $("sub-triage");
    if (subTriage) subTriage.textContent = String(needsTriage);
    const subInv = $("sub-investigate");
    if (subInv) subInv.textContent = String(investigate);

    const kpiSwarm = $("kpi-swarm");
    $("swarm-label").textContent = "検査・組立 Swarm";
    if (kpiSwarm) kpiSwarm.textContent = String(s.board_total ?? 0);
    const woTotal = Number((s.work_orders && s.work_orders.total) || 0);
    const woVerified = Number((s.work_orders && s.work_orders.verified) || 0);
    const importErrs = Number(s.import_errors || 0);
    const woEl = $("sub-wo");
    if (woEl) woEl.textContent = `作業票 ${woTotal}`;
    const verEl = $("sub-verified");
    if (verEl) verEl.textContent = `✓ 検証済 ${woVerified}`;
    const errEl = $("sub-err");
    if (errEl) {
      errEl.textContent = `エラー ${importErrs}`;
      errEl.setAttribute("fill", importErrs > 0 ? "#ff4d1a" : "#4a515c");
    }

    const kpiRelease = $("kpi-release");
    if (kpiRelease) {
      kpiRelease.textContent = String(
        (s.release_candidates && s.release_candidates.pending) || 0
      );
    }

    const kpiDream = $("kpi-dream");
    if (kpiDream) kpiDream.textContent = String(s.dream_findings ?? 0);
    const dreamTime = $("dream-time");
    if (dreamTime) {
      dreamTime.textContent = `合成プローブ · ${formatUtcShort(s.last_dream)}`;
    }

    if (!isLan) {
      renderCycle(s.cycle);
      updateIntakeManifold(s.feedback_ports);
      updateBeltCapsules(s.issue_items);
      renderIssues(s.issue_items);
      renderEvents(s.events);
      renderBoard(s.cycle_board);
      if (Object.prototype.hasOwnProperty.call(s, "processing_report")) {
        renderProcessingReport(s.processing_report);
      }
      updatePager(s.next);
    }
  }

  const requestForm = $("operator-request-form");
  let requestPending = null;
  let requestBusy = false;
  let intakeReady = false;
  let intakeRoutes = null;

  async function refreshOperatorRequests() {
    if (!requestForm) return;
    const route = $("operator-route");
    const submit = $("operator-submit");
    const empty = $("operator-empty");
    try {
      const response = await fetch("/api/operator-requests", { cache: "no-store" });
      if (!response.ok) throw new Error("request history unavailable");
      const snapshot = await response.json();
      const signature = JSON.stringify(snapshot.routes);
      if (signature !== intakeRoutes) {
        intakeRoutes = signature;
        const placeholder = new Option("ルートを選ぶ", "", true, true);
        placeholder.disabled = true;
        route.replaceChildren(placeholder, ...snapshot.routes.map(
          ([area, code]) => new Option(area + " / " + code, area + "/" + code)
        ));
      }
      intakeReady = snapshot.ready && snapshot.routes.length > 0;
      empty.textContent = !snapshot.ready
        ? "同じデータベースで cycle を起動してください。"
        : !snapshot.routes.length ? "この設定に作業ルートがありません。"
        : snapshot.items.length ? "" : "依頼はまだありません。";
      const labels = {
        received: "受付済み", triage: "仕分け・確認待ち", queued: "再試行待ち",
        running: "実行中", committing: "統合中", waiting: "承認待ち",
        merged: "統合済み（本番未反映）", superseded: "差し替え待ち",
        exhausted: "試行終了", blocked: "保留", unreproduced: "再現せず"
      };
      $("operator-receipts").replaceChildren(...snapshot.items.map(item => {
        const li = document.createElement("li");
        const badge = document.createElement("strong");
        badge.textContent = labels[item.state] || "処理終了";
        const id = document.createElement("code");
        id.textContent = item.id;
        const description = document.createElement("span");
        description.textContent = item.area + " / " + item.code +
          (item.attempts ? " · 試行 " + item.attempts : "");
        li.append(badge, id, description);
        if (item.note) {
          const note = document.createElement("p");
          note.textContent = item.note;
          li.append(note);
        }
        return li;
      }));
    } catch (_) {
      intakeReady = false;
      empty.textContent = "受付の更新に失敗しました。";
    } finally {
      route.disabled = !intakeReady || requestBusy;
      submit.disabled = !intakeReady || requestBusy;
    }
  }

  requestForm?.addEventListener("submit", async (event) => {
    event.preventDefault();
    const route = $("operator-route");
    const submit = $("operator-submit");
    const feedback = $("operator-feedback");
    const note = $("operator-note");
    if (requestBusy || !intakeReady || !route.value) return;
    const [area, code] = route.value.split("/");
    const value = note.value;
    if (!requestPending || requestPending.area !== area ||
        requestPending.code !== code || requestPending.note !== value) {
      requestPending = { id: crypto.randomUUID().replaceAll("-", ""), area, code, note: value };
    }
    requestBusy = true;
    submit.disabled = true;
    route.disabled = true;
    note.disabled = true;
    feedback.textContent = "送信中…";
    try {
      const response = await fetch("/api/operator-requests", {
        method: "POST",
        headers: { "Content-Type": "application/json", "X-Factory-Request": "1" },
        body: JSON.stringify(requestPending),
      });
      if (!response.ok) {
        feedback.textContent = response.status === 422
          ? "この依頼は登録できませんでした。作業ルートを確認してください。"
          : "受付を確認できませんでした。同じ内容で再送できます。";
        return;
      }
      const { id } = await response.json();
      feedback.textContent = "受け付けました。受付番号 " + id;
      note.value = "";
      route.value = "";
      requestPending = null;
      await refreshOperatorRequests();
    } catch (_) {
      feedback.textContent = "受付を確認できませんでした。同じ内容で再送できます。";
    } finally {
      requestBusy = false;
      submit.disabled = !intakeReady;
      route.disabled = !intakeReady;
      note.disabled = false;
    }
  });

  async function refreshNow(fromClick = false) {
    if (state.loading) return;
    state.loading = true;
    const btn = $("refresh-btn");
    if (btn) btn.classList.add("is-loading");
    try {
      const url = afterCursor
        ? `/api/status?after=${encodeURIComponent(afterCursor)}`
        : "/api/status";
      const res = await fetch(url, { cache: "no-store" });
      if (!res.ok) throw new Error("snapshot unavailable");
      applySnapshot(await res.json());
      await refreshOperatorRequests();
      if (fromClick) reactMascot("更新ヨシ!", true);
    } catch (_) {
      // Preserve the dated record, but do not present an old poll as fresh.
      $("health-rack").className = "status-chip stale";
      $("health-label").textContent = "更新失敗";
    } finally {
      state.loading = false;
      if (btn) btn.classList.remove("is-loading");
    }
  }

  function syncAnimationToggle() {
    document.body.classList.toggle("anim-paused", !state.animEnabled);
    const btn = $("anim-toggle-btn");
    if (btn) {
      btn.setAttribute("aria-pressed", state.animEnabled ? "true" : "false");
      const sp = btn.querySelector(".t-state");
      if (sp) sp.textContent = state.animEnabled ? "ON" : "OFF";
    }
  }

  function syncAutoRefresh() {
    if (state.pollTimer !== null) {
      clearInterval(state.pollTimer);
      state.pollTimer = null;
    }
    const btn = $("auto-toggle");
    if (btn) {
      btn.setAttribute("aria-pressed", state.autoRefresh ? "true" : "false");
      const sp = btn.querySelector(".t-state");
      if (sp) sp.textContent = state.autoRefresh ? "ON" : "OFF";
    }
    if (state.autoRefresh) {
      state.pollTimer = setInterval(() => {
        if (document.visibilityState === "visible") refreshNow(false);
      }, 5000);
    }
  }

  // CRT Mascot pointer eye-tracking
  const pupils = $("mascot-pupils");
  const crt = $("crt-mascot");
  if (pupils && crt) {
    window.addEventListener(
      "pointermove",
      (e) => {
        if (!state.animEnabled) return;
        const rect = crt.getBoundingClientRect();
        if (!rect.width || !rect.height) return;
        const cx = rect.left + rect.width * 0.5;
        const cy = rect.top + rect.height * 0.52;
        const dx = Math.max(-1, Math.min(1, (e.clientX - cx) / 360));
        const dy = Math.max(-1, Math.min(1, (e.clientY - cy) / 260));
        pupils.setAttribute(
          "transform",
          `translate(${(dx * 4.2).toFixed(1)}, ${(dy * 2.8).toFixed(1)})`
        );
      },
      { passive: true }
    );

    const onMascotClick = () => {
      state.cheerIdx = (state.cheerIdx + 1) % CHEERS.length;
      reactMascot(CHEERS[state.cheerIdx], true);
    };
    crt.addEventListener("click", onMascotClick);
    crt.addEventListener("keydown", (e) => {
      if (e.key === "Enter" || e.key === " ") {
        e.preventDefault();
        onMascotClick();
      }
    });
  }

  // Interactive Station Clicks on Left Flow -> Contextual Right Rail Inspector
  for (const node of document.querySelectorAll(".station-hit[data-inspect]")) {
    const inspect = () => {
      const target = node.dataset.inspect || "issues";
      const filter = node.dataset.filter || "";
      for (const other of document.querySelectorAll(".station-hit[data-inspect]")) {
        other.classList.toggle("is-selected", other === node);
      }
      if (target === "issues" && !isLan) {
        switchTab("issues");
        if (filter) setFilter(filter);
        reactMascot(
          filter === "friction"
            ? "操作シグナル!"
            : filter === "product"
            ? "不具合チェック!"
            : "ぜんぶ表示!",
          true
        );
      } else if (target === "swarm" && !isLan) {
        switchTab("swarm");
        reactMascot("掲示板を確認!", true);
      } else {
        switchTab("rsi");
        reactMascot("隔離ラボ確認!", true);
      }
    };
    node.addEventListener("click", inspect);
    node.addEventListener("keydown", (e) => {
      if (e.key === "Enter" || e.key === " ") {
        e.preventDefault();
        inspect();
      }
    });
  }

  // Interactive LAB-B A/B Simulator Lever
  const abLever = $("ab-sim-lever");
  if (abLever) {
    const flip = (e) => {
      e.stopPropagation();
      applySimMode(state.simMode === "after" ? "before" : "after", true);
      switchTab("rsi");
    };
    abLever.addEventListener("click", flip);
    abLever.addEventListener("keydown", (e) => {
      if (e.key === "Enter" || e.key === " ") {
        e.preventDefault();
        flip(e);
      }
    });
  }

  // Right Rail Hardware Tabs
  for (const btn of document.querySelectorAll(".hw-tab[data-tab]")) {
    btn.addEventListener("click", () => switchTab(btn.dataset.tab || "issues"));
  }

  // Issue Filter Chips & Search
  for (const btn of document.querySelectorAll(".filter-chip[data-filter]")) {
    btn.addEventListener("click", () => setFilter(btn.dataset.filter || "all"));
  }
  const searchInput = $("issue-search");
  if (searchInput) {
    searchInput.addEventListener("input", (e) => {
      state.query = e.target.value || "";
      applyIssueFilter();
    });
  }

  // Top Controls
  const animBtn = $("anim-toggle-btn");
  if (animBtn) {
    animBtn.addEventListener("click", () => {
      state.animEnabled = !state.animEnabled;
      syncAnimationToggle();
    });
  }
  const autoBtn = $("auto-toggle");
  if (autoBtn) {
    autoBtn.addEventListener("click", () => {
      state.autoRefresh = !state.autoRefresh;
      syncAutoRefresh();
    });
  }
  const panel = $("cycle-board");
  if (!isLan && panel) {
    const board = JSON.parse(panel.dataset.initial);
    delete panel.dataset.initial;
    renderBoard(board);
    if (board && !afterCursor) state.tab = "swarm";
  }
  applySimMode("after", false);
  void refreshOperatorRequests();
  syncAnimationToggle();
  syncAutoRefresh();
  switchTab(state.tab);
})();
