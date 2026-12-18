(() => {
  const SVG_NS = "http://www.w3.org/2000/svg";
  const CHEERS = ["ヨシ!", "確認中!", "おまかせ!"];
  const DIALOGUE_INTRO =
    "工場の状況や判断について話せます。調査を任せたいときは、下の「委任先」を切り替えてください。";
  const DIALOGUE_DEFAULT_STATUS =
    "会話はローカルに保存されます。承認は右の「承認」タブで行います。";
  const APPROVAL_HINT_ENABLED =
    "内容を確認して「承認する」を押すと、管理された control/approval にダイジェストを渡します。次の巡回で再評価・適用されます。";
  const APPROVAL_HINT_DISABLED =
    "この画面は内容の確認用です。承認を渡すには、ダッシュボードを --control <DIR> 付きで起動します。";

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
    dialogue: null,
    dialogueSignature: null,
    dialogueChangedAt: 0,
    dialogueLastMessageKey: null,
    dialogueBusy: false,
    dialogueInitialized: false,
    dialogueAgentsReady: false,
    dialogueNoticeTimer: null,
    goalBusy: false,
    mascotSayBeforeDialogue: null,
    approval: null,
    approvalSignature: null,
    approvalTarget: null,
    approvalBusy: false,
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

  function formatMessageTime(iso) {
    if (!iso) return "";
    const date = new Date(iso);
    if (Number.isNaN(date.getTime())) return "";
    try {
      return new Intl.DateTimeFormat("ja-JP", {
        hour: "2-digit",
        minute: "2-digit",
      }).format(date);
    } catch (_) {
      return "";
    }
  }

  function formatGoalOrigin(goal) {
    if (goal && goal.origin === "human") {
      const at = formatMessageTime(goal.updated_at);
      return at ? `あなたが設定 · ${at}` : "あなたが設定";
    }
    return "初期方針 — README より";
  }

  function makeDialogueNode(tag, className = "", text = undefined) {
    const el = document.createElement(tag);
    if (className) el.className = className;
    if (text !== undefined) el.textContent = text;
    return el;
  }

  function setDialogueStatus(text, kind = "") {
    const el = $("dialogue-status");
    if (!el) return;
    el.classList.toggle("is-error", kind === "error");
    el.classList.toggle("is-ok", kind === "ok");
    el.textContent = text;
    if (state.dialogueNoticeTimer !== null) {
      clearTimeout(state.dialogueNoticeTimer);
      state.dialogueNoticeTimer = null;
    }
    if (text !== DIALOGUE_DEFAULT_STATUS && kind !== "error") {
      state.dialogueNoticeTimer = setTimeout(() => {
        setDialogueStatus(DIALOGUE_DEFAULT_STATUS);
      }, 4500);
    }
  }

  function syncDialogueEntry() {
    if (isLan) return;
    const count = Number(state.dialogue && state.dialogue.pending_count) || 0;
    const badge = $("dialogue-cta-count");
    if (badge) {
      badge.textContent = String(count);
      badge.hidden = count <= 0;
    }
    const trigger = $("crt-mascot");
    if (trigger) {
      trigger.setAttribute(
        "aria-label",
        count > 0
          ? `ファクトリーくん（クリックでFactoryと対話を開く。確認待ち ${count} 件）`
          : "ファクトリーくん（クリックでFactoryと対話を開く）"
      );
    }
  }

  function syncDialogueBusy() {
    const busy = state.dialogueBusy;
    const send = $("dialogue-send");
    if (send) send.disabled = busy;
    const edit = $("goal-edit-btn");
    if (edit) edit.disabled = busy;
  }

  function setGoalBusy(busy) {
    state.goalBusy = busy;
    for (const id of ["goal-save-btn", "goal-cancel-btn", "goal-close-btn"]) {
      const el = $(id);
      if (el) el.disabled = busy;
    }
    const save = $("goal-save-btn");
    if (save) save.textContent = busy ? "保存しています…" : "この方針を保存";
  }

  function setGoalError(message) {
    const el = $("goal-form-error");
    if (!el) return;
    el.hidden = !message;
    el.textContent = message || "";
  }

  function dialogueAgentItems(dialogue) {
    const items =
      dialogue && dialogue.agents && Array.isArray(dialogue.agents.items)
        ? dialogue.agents.items
        : [];
    const valid = items.filter(
      (item) => item && typeof item.id === "string" && typeof item.label === "string"
    );
    return valid.length
      ? valid
      : [{ id: "factory", label: "Factory（ローカル）", kind: "local" }];
  }

  function dialogueAgentLabel(id) {
    const items = dialogueAgentItems(state.dialogue);
    if (id === "factory" || !id) return "Factory（ローカル）";
    const match = items.find((item) => item.id === id);
    return match ? match.label : id;
  }

  function buildDialogueMessage(role, body, at, pending = false, agent = null) {
    const isHuman = role === "human";
    const agentId = !isHuman && agent && agent !== "factory" ? String(agent) : "factory";
    const senderLabel =
      agentId === "factory" ? "FACTORY" : dialogueAgentLabel(agentId).toUpperCase();
    const avatarText =
      agentId === "factory"
        ? "F"
        : Array.from(dialogueAgentLabel(agentId).trim())[0]?.toUpperCase() || "A";
    const wrap = makeDialogueNode("div", "message");
    wrap.classList.toggle("is-human", isHuman);
    wrap.classList.toggle("is-pending", pending);
    if (agentId !== "factory") wrap.dataset.agent = agentId;

    const meta = makeDialogueNode("div", "msg-meta");
    const avatar = makeDialogueNode("span", "msg-avatar", isHuman ? "あ" : avatarText);
    avatar.setAttribute("aria-hidden", "true");
    const label = makeDialogueNode("span", "", isHuman ? "あなた" : senderLabel);
    if (!isHuman && agentId !== "factory") label.className = "msg-agent-name";
    meta.append(avatar, label);
    if (at) {
      const time = document.createElement("time");
      time.className = "msg-time";
      time.dateTime = at;
      time.textContent = formatMessageTime(at);
      meta.appendChild(time);
    }

    const bubble = makeDialogueNode("div", "msg-bubble", body);
    wrap.append(meta, bubble);
    return wrap;
  }

  function syncDialogueAgentUi() {
    const select = $("dialogue-agent");
    const input = $("dialogue-input");
    const hint = $("dialogue-route-hint");
    if (!select) return;
    const chosen = select.value || "factory";
    const label = dialogueAgentLabel(chosen);
    if (input) {
      input.placeholder = chosen === "factory" ? "Factoryに聞く…" : `${label}に依頼する…`;
    }
    if (hint) {
      hint.textContent =
        chosen === "factory"
          ? "工場の記録をもとに応答します"
          : "会話と長期目標を委任先に渡します";
    }
  }

  function syncDialogueAgents(listing) {
    const select = $("dialogue-agent");
    if (!select) return;
    const first = !state.dialogueAgentsReady;
    const previous = select.value;
    const items = dialogueAgentItems({ agents: listing });
    select.replaceChildren();
    for (const item of items) {
      const option = document.createElement("option");
      option.value = item.id;
      option.textContent = item.label;
      select.appendChild(option);
    }
    let stored = "";
    if (first) {
      try {
        stored = window.localStorage.getItem("factory-dialogue-agent") || "";
      } catch (_) {
        stored = "";
      }
    }
    const fallback = (listing && listing.default) || items[0].id;
    let wanted = first ? stored || fallback : previous || fallback;
    if (!items.some((item) => item.id === wanted)) wanted = fallback;
    if (!items.some((item) => item.id === wanted)) wanted = items[0].id;
    select.value = wanted;
    state.dialogueAgentsReady = true;
    syncDialogueAgentUi();
  }

  function renderDialogue(dialogue, options = {}) {
    const thread = $("dialogue-thread");
    if (!thread || !dialogue || typeof dialogue !== "object") return;
    const signature = JSON.stringify(dialogue);
    if (!options.force && state.dialogueSignature === signature) {
      state.dialogue = dialogue;
      syncDialogueEntry();
      return;
    }
    const firstRender = !state.dialogueInitialized;
    const previousScroll = thread.scrollTop;
    const wasNearBottom =
      thread.scrollHeight - thread.scrollTop - thread.clientHeight < 80;
    state.dialogue = dialogue;
    state.dialogueSignature = signature;
    state.dialogueChangedAt = Date.now();
    if (dialogue.agents) syncDialogueAgents(dialogue.agents);

    const goal = dialogue.goal && typeof dialogue.goal === "object" ? dialogue.goal : {};
    const goalText = $("goal-text");
    if (goalText) goalText.textContent = goal.long_term_goal || "—";
    const goalSummary = $("goal-summary");
    if (goalSummary) {
      goalSummary.textContent = goal.long_term_goal || "—";
      goalSummary.title = goal.long_term_goal || "";
    }
    const goalWhy = $("goal-why");
    if (goalWhy) goalWhy.textContent = goal.why || "—";
    const goalGuardrails = $("goal-guardrails");
    if (goalGuardrails) goalGuardrails.textContent = goal.guardrails || "—";
    const goalOrigin = $("goal-origin");
    if (goalOrigin) goalOrigin.textContent = formatGoalOrigin(goal);

    thread.replaceChildren();
    const messages = Array.isArray(dialogue.messages) ? dialogue.messages : [];
    const lastMessage = messages.length ? messages[messages.length - 1] : null;
    const lastMessageKey = lastMessage
      ? `${messages.length}:${lastMessage.role}:${lastMessage.agent || ""}:${lastMessage.at || ""}:${String(lastMessage.body || "").slice(0, 48)}`
      : "";
    const announceReply =
      state.dialogueInitialized &&
      Boolean(state.dialogueLastMessageKey) &&
      lastMessage &&
      lastMessage.role === "factory" &&
      lastMessageKey !== state.dialogueLastMessageKey;
    state.dialogueLastMessageKey = lastMessageKey;
    if (messages.length === 0) {
      thread.appendChild(buildDialogueMessage("factory", DIALOGUE_INTRO, ""));
    } else {
      for (const message of messages) {
        if (!message || (message.role !== "human" && message.role !== "factory")) continue;
        thread.appendChild(
          buildDialogueMessage(
            message.role,
            String(message.body || ""),
            message.at,
            false,
            message.agent || null
          )
        );
      }
    }
    if (announceReply) {
      const announcer = $("dialogue-announcer");
      if (announcer) {
        const sender =
          lastMessage.agent && lastMessage.agent !== "factory"
            ? dialogueAgentLabel(lastMessage.agent)
            : "Factory";
        announcer.textContent = `${sender}: ${lastMessage.body}`;
      }
    }

    if (options.forceScroll || firstRender || wasNearBottom) {
      thread.scrollTop = thread.scrollHeight;
    } else {
      thread.scrollTop = previousScroll;
    }
    state.dialogueInitialized = true;
    syncDialogueEntry();
    syncDialogueBusy();
  }

  async function postDialogue(payload) {
    const res = await fetch("/api/dialogue", {
      method: "POST",
      cache: "no-store",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(payload),
    });
    let data = null;
    try {
      data = await res.json();
    } catch (_) {
      data = null;
    }
    if (!res.ok || !data || !data.dialogue) {
      const error = new Error("dialogue request failed");
      error.status = res.status;
      throw error;
    }
    return data.dialogue;
  }

  function autoGrowDialogueInput() {
    const input = $("dialogue-input");
    if (!input) return;
    input.style.height = "auto";
    input.style.height = `${Math.min(input.scrollHeight, 96)}px`;
  }

  function scrollDialogueToBottom() {
    const thread = $("dialogue-thread");
    if (thread) thread.scrollTop = thread.scrollHeight;
  }

  function openDialogue() {
    const drawer = $("dialogue-drawer");
    if (!drawer) return;
    if (!drawer.open) {
      const say = $("mascot-say");
      state.mascotSayBeforeDialogue = say ? say.textContent : null;
      try {
        if (typeof drawer.show === "function") drawer.show();
        else drawer.setAttribute("open", "");
      } catch (_) {
        drawer.setAttribute("open", "");
      }
      if (say) say.textContent = "対話中!";
      document.documentElement.classList.add("is-dialogue-open");
    }
    if (window.location.hash !== "#dialogue") {
      history.replaceState(
        null,
        "",
        `${window.location.pathname}${window.location.search}#dialogue`
      );
    }
    requestAnimationFrame(() => {
      scrollDialogueToBottom();
      const input = $("dialogue-input");
      if (input && !state.dialogueBusy) input.focus({ preventScroll: true });
    });
  }

  function closeDialogue() {
    const drawer = $("dialogue-drawer");
    if (drawer && drawer.open) {
      if (typeof drawer.close === "function") drawer.close();
      else drawer.removeAttribute("open");
    }
    finishDialogueClose();
  }

  function finishDialogueClose() {
    document.documentElement.classList.remove("is-dialogue-open");
    if (window.location.hash === "#dialogue") {
      history.replaceState(null, "", window.location.pathname + window.location.search);
    }
    const say = $("mascot-say");
    if (say && state.mascotSayBeforeDialogue !== null) {
      say.textContent = state.mascotSayBeforeDialogue;
      state.mascotSayBeforeDialogue = null;
    }
    const trigger = $("crt-mascot");
    if (trigger) trigger.focus({ preventScroll: true });
  }

  async function sendDialogueMessage(rawText) {
    if (state.dialogueBusy || state.goalBusy) return;
    const input = $("dialogue-input");
    const agentSelect = $("dialogue-agent");
    const agent = (agentSelect && agentSelect.value) || "factory";
    const fromComposer = typeof rawText !== "string";
    const text = String(fromComposer ? (input ? input.value : "") : rawText).trim();
    if (!text) return;
    state.dialogueBusy = true;
    syncDialogueBusy();
    setDialogueStatus("Factoryが記録を確認しています…");
    const thread = $("dialogue-thread");
    if (thread) {
      for (const placeholder of thread.querySelectorAll(".dialogue-placeholder")) {
        placeholder.remove();
      }
      thread.append(
        buildDialogueMessage("human", text, ""),
        buildDialogueMessage("factory", "応答を待っています…", "", true, agent)
      );
      thread.scrollTop = thread.scrollHeight;
    }
    if (input && fromComposer) {
      input.value = "";
      input.style.height = "auto";
    }
    try {
      const dialogue = await postDialogue({ action: "ask", message: text, agent });
      state.dialogueBusy = false;
      renderDialogue(dialogue, { forceScroll: true });
      setDialogueStatus("応答を記録しました。", "ok");
      if (input && !state.dialogueBusy) input.focus({ preventScroll: true });
    } catch (error) {
      state.dialogueBusy = false;
      renderDialogue(state.dialogue, { force: true, forceScroll: true });
      if (input && fromComposer) {
        if (!input.value) input.value = text;
        autoGrowDialogueInput();
        input.focus({ preventScroll: true });
      }
      setDialogueStatus(
        error && error.status === 502
          ? `${dialogueAgentLabel(agent)}から応答を得られませんでした。記録は変更されていません。`
          : "送信できませんでした。記録は変更されていません。",
        "error"
      );
    } finally {
      syncDialogueBusy();
    }
  }

  function openGoalDialog() {
    const dialog = $("goal-dialog");
    if (!dialog || dialog.open || !state.dialogue || state.dialogueBusy) return;
    const goal = state.dialogue.goal || {};
    $("goal-input").value = goal.long_term_goal || "";
    $("goal-why-input").value = goal.why || "";
    $("goal-guardrails-input").value = goal.guardrails || "";
    setGoalError("");
    setGoalBusy(false);
    if (typeof dialog.showModal === "function") dialog.showModal();
    else dialog.setAttribute("open", "");
    $("goal-input").focus();
  }

  async function saveGoal(event) {
    event.preventDefault();
    if (state.goalBusy) return;
    const values = {
      long_term_goal: $("goal-input").value.trim(),
      why: $("goal-why-input").value.trim(),
      guardrails: $("goal-guardrails-input").value.trim(),
    };
    if (!values.long_term_goal || !values.why || !values.guardrails) {
      setGoalError("3つとも入力してください。空にはできません。");
      return;
    }
    if (
      Array.from(values.long_term_goal).length > 240 ||
      Array.from(values.why).length > 360 ||
      Array.from(values.guardrails).length > 400
    ) {
      setGoalError("入力が長すぎます。文字数の上限を確認してください。");
      return;
    }
    setGoalError("");
    setGoalBusy(true);
    try {
      const dialogue = await postDialogue({ action: "save_goal", ...values });
      setGoalBusy(false);
      renderDialogue(dialogue, { forceScroll: false });
      const dialog = $("goal-dialog");
      if (dialog) {
        if (typeof dialog.close === "function") dialog.close();
        else dialog.removeAttribute("open");
      }
      setDialogueStatus("長期目標を更新しました。", "ok");
    } catch (_) {
      setGoalBusy(false);
      setGoalError("保存できませんでした。記録は変更されていません。");
    }
  }

  function approvalItems(approval) {
    const items = approval && Array.isArray(approval.items) ? approval.items : [];
    return items.filter(
      (item) => item && typeof item.id === "string" && /^[0-9a-f]{64}$/.test(item.id)
    );
  }

  function buildApprovalCard(item, enabled) {
    const sent = Boolean(item.approval_present);
    const card = makeDialogueNode("article", "approval-card");
    card.dataset.approvalId = item.id;
    const top = makeDialogueNode("div", "approval-card-top");
    top.append(
      makeDialogueNode("span", "approval-target", String(item.target_label || "変更")),
      makeDialogueNode(
        "span",
        `approval-badge${sent ? " is-sent" : ""}`,
        sent ? "承認を渡しました" : "確認待ち"
      )
    );
    card.append(top);
    card.appendChild(makeDialogueNode("h3", "approval-title", String(item.title || "—")));
    card.appendChild(
      makeDialogueNode("p", "approval-change", String(item.change || "—"))
    );
    card.appendChild(
      makeDialogueNode(
        "p",
        "approval-why",
        `${item.assessment || "評価の要約はまだありません"}。長期目標では「${item.goal_link || "長期目標"}」につながる仮説です。`
      )
    );
    const details = document.createElement("details");
    details.className = "approval-details";
    const summary = document.createElement("summary");
    summary.textContent = "根拠と限界を見る";
    details.appendChild(summary);
    const list = document.createElement("ul");
    for (const entry of Array.isArray(item.evidence) ? item.evidence : []) {
      list.appendChild(makeDialogueNode("li", "", String(entry)));
    }
    if (list.children.length) details.appendChild(list);
    details.appendChild(
      makeDialogueNode(
        "p",
        "",
        String(item.limits || "根拠の限界はまだ記録されていません。")
      )
    );
    card.appendChild(details);

    const footer = makeDialogueNode("div", "approval-footer");
    if (sent) {
      const line = makeDialogueNode("p", "approval-sent");
      line.append(makeDialogueNode("span", "approval-sent-dot"));
      line.appendChild(
        document.createTextNode(
          item.requested_at
            ? `${formatMessageTime(item.requested_at)} に control/approval へダイジェストを渡しました。次の巡回で反映されます。`
            : "control/approval に同じダイジェストがあります。次の巡回で反映されます。"
        )
      );
      footer.appendChild(line);
    } else if (enabled) {
      const button = makeDialogueNode(
        "button",
        "approve-button",
        "内容を確認して承認する"
      );
      button.type = "button";
      button.dataset.approveId = item.id;
      footer.appendChild(button);
    } else {
      footer.appendChild(
        makeDialogueNode(
          "p",
          "approval-locked",
          "起動時に --control を指定すると、この画面から承認を渡せます。"
        )
      );
    }
    card.appendChild(footer);
    return card;
  }

  function renderApprovals(approval) {
    const stack = $("approval-stack");
    if (!stack) return;
    const view =
      approval && typeof approval === "object"
        ? approval
        : { enabled: false, items: [] };
    state.approval = view;
    const enabled = Boolean(view.enabled);
    const items = approvalItems(view);
    const hint = $("approval-hint");
    if (hint) {
      hint.textContent = enabled ? APPROVAL_HINT_ENABLED : APPROVAL_HINT_DISABLED;
      hint.classList.toggle("is-disabled", !enabled);
    }
    const pending = Number(state.dialogue && state.dialogue.pending_count) || items.length;
    const tabCount = $("approval-count");
    if (tabCount) tabCount.textContent = String(pending);
    const total = $("approval-total");
    if (total) total.textContent = `${pending}件`;
    const signature = JSON.stringify(view);
    if (signature === state.approvalSignature) return;
    state.approvalSignature = signature;
    stack.replaceChildren();
    if (!items.length) {
      stack.appendChild(makeDialogueNode("div", "empty-card", "確認待ちの変更はありません"));
      return;
    }
    for (const item of items) stack.appendChild(buildApprovalCard(item, enabled));
  }

  function setApprovalBusy(busy) {
    state.approvalBusy = busy;
    for (const id of ["approval-cancel-btn", "approval-confirm-btn", "approval-close-btn"]) {
      const el = $(id);
      if (el) el.disabled = busy;
    }
    const confirm = $("approval-confirm-btn");
    if (confirm) confirm.textContent = busy ? "承認を渡しています…" : "承認を渡す";
  }

  function setApprovalError(message) {
    const el = $("approval-form-error");
    if (!el) return;
    el.hidden = !message;
    el.textContent = message || "";
  }

  function closeApprovalDialog(force = false) {
    const dialog = $("approval-dialog");
    if (!dialog || !dialog.open || (state.approvalBusy && !force)) return;
    if (typeof dialog.close === "function") dialog.close();
    else dialog.removeAttribute("open");
  }

  function openApprovalDialog(digest) {
    if (!digest || state.approvalBusy) return;
    const item = approvalItems(state.approval).find((entry) => entry.id === digest);
    const dialog = $("approval-dialog");
    if (!item || item.approval_present || !dialog) return;
    state.approvalTarget = item;
    $("approval-confirm-target").textContent = String(item.target_label || "変更");
    $("approval-confirm-title").textContent = String(item.title || "—");
    $("approval-confirm-change").textContent = String(item.change || "—");
    $("approval-confirm-digest").textContent = `digest ${digest.slice(0, 16)}…`;
    setApprovalError("");
    setApprovalBusy(false);
    if (typeof dialog.showModal === "function") dialog.showModal();
    else dialog.setAttribute("open", "");
    const cancel = $("approval-cancel-btn");
    if (cancel) cancel.focus({ preventScroll: true });
  }

  async function submitApproval(event) {
    event.preventDefault();
    if (state.approvalBusy || !state.approvalTarget) return;
    const digest = state.approvalTarget.id;
    setApprovalError("");
    setApprovalBusy(true);
    try {
      const res = await fetch("/api/approval", {
        method: "POST",
        cache: "no-store",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ action: "approve", digest }),
      });
      let data = null;
      try {
        data = await res.json();
      } catch (_) {
        data = null;
      }
      if (!res.ok || !data || !data.ok || !data.approval) {
        const error = new Error("approval request failed");
        error.status = res.status;
        throw error;
      }
      setApprovalBusy(false);
      state.approvalTarget = null;
      closeApprovalDialog(true);
      renderApprovals(data.approval);
      const announcer = $("approval-announcer");
      if (announcer) announcer.textContent = "承認を渡しました。次の巡回で反映されます。";
    } catch (error) {
      setApprovalBusy(false);
      setApprovalError(
        error && error.status === 409
          ? "この候補はもう確認待ちではないか、別の承認が入っています。画面を更新して確認してください。"
          : "承認を渡せませんでした。記録は変更されていません。しばらくしてからお試しください。"
      );
    }
  }

  function setupApprovals() {
    if (isLan) return;
    const pane = $("approvals");
    if (pane && pane.dataset.initial) {
      try {
        renderApprovals(JSON.parse(pane.dataset.initial));
      } catch (_) {
        // The next poll will fill the pane from /api/status.
      }
      delete pane.dataset.initial;
    }
    const stack = $("approval-stack");
    if (stack) {
      stack.addEventListener("click", (event) => {
        const target =
          event.target instanceof Element ? event.target.closest("[data-approve-id]") : null;
        if (target) openApprovalDialog(target.dataset.approveId || "");
      });
    }
    const form = $("approval-form");
    if (form) form.addEventListener("submit", submitApproval);
    for (const id of ["approval-cancel-btn", "approval-close-btn"]) {
      const button = $(id);
      if (button) button.addEventListener("click", () => closeApprovalDialog());
    }
    const dialog = $("approval-dialog");
    if (dialog) {
      dialog.addEventListener("cancel", (event) => {
        if (state.approvalBusy) event.preventDefault();
      });
      dialog.addEventListener("click", (event) => {
        if (event.target === dialog && !state.approvalBusy) dialog.close();
      });
      dialog.addEventListener("close", () => {
        setApprovalError("");
      });
    }
  }

  function setupDialogue() {
    const drawer = $("dialogue-drawer");
    if (!drawer || isLan) return;
    let initial = null;
    try {
      initial = JSON.parse(drawer.dataset.initial || "null");
    } catch (_) {
      initial = null;
    }
    delete drawer.dataset.initial;
    if (initial) renderDialogue(initial, { force: true, forceScroll: true });

    const closeBtn = $("dialogue-close-btn");
    if (closeBtn) closeBtn.addEventListener("click", closeDialogue);
    drawer.addEventListener("close", () => {
      if (!drawer.open) finishDialogueClose();
    });
    document.addEventListener("keydown", (event) => {
      if (event.key !== "Escape" || !drawer.open) return;
      const goalDialog = $("goal-dialog");
      const approvalDialog = $("approval-dialog");
      if ((goalDialog && goalDialog.open) || (approvalDialog && approvalDialog.open)) return;
      event.preventDefault();
      closeDialogue();
    });
    document.addEventListener("pointerdown", (event) => {
      if (!drawer.open) return;
      const goalDialog = $("goal-dialog");
      const approvalDialog = $("approval-dialog");
      if ((goalDialog && goalDialog.open) || (approvalDialog && approvalDialog.open)) return;
      const target = event.target;
      if (!(target instanceof Node)) return;
      if (drawer.contains(target)) return;
      if (target instanceof Element && target.closest("#crt-mascot")) return;
      closeDialogue();
    });

    const suggestions = $("dialogue-suggestions");
    if (suggestions) {
      suggestions.addEventListener("click", (event) => {
        const target = event.target instanceof Element ? event.target.closest("[data-prompt]") : null;
        if (!target) return;
        sendDialogueMessage(target.dataset.prompt || "");
      });
    }

    const form = $("dialogue-form");
    if (form) {
      form.addEventListener("submit", (event) => {
        event.preventDefault();
        sendDialogueMessage();
      });
    }
    const agentSelect = $("dialogue-agent");
    if (agentSelect) {
      agentSelect.addEventListener("change", () => {
        try {
          window.localStorage.setItem("factory-dialogue-agent", agentSelect.value);
        } catch (_) {
          // Storage can be disabled; the choice still applies to this page.
        }
        syncDialogueAgentUi();
      });
    }
    const input = $("dialogue-input");
    if (input) {
      input.addEventListener("input", autoGrowDialogueInput);
      input.addEventListener("keydown", (event) => {
        if (
          event.key === "Enter" &&
          !event.shiftKey &&
          !event.isComposing &&
          event.keyCode !== 229
        ) {
          event.preventDefault();
          const composer = $("dialogue-form");
          if (composer) composer.requestSubmit();
        }
      });
    }

    const editBtn = $("goal-edit-btn");
    if (editBtn) editBtn.addEventListener("click", openGoalDialog);
    const goalDialog = $("goal-dialog");
    const goalForm = $("goal-form");
    if (goalForm) goalForm.addEventListener("submit", saveGoal);
    if (goalDialog) {
      goalDialog.addEventListener("click", (event) => {
        if (event.target === goalDialog && !state.goalBusy && typeof goalDialog.close === "function") {
          goalDialog.close();
        }
      });
      goalDialog.addEventListener("cancel", (event) => {
        if (state.goalBusy) event.preventDefault();
      });
    }
    for (const id of ["goal-close-btn", "goal-cancel-btn"]) {
      const btn = $(id);
      if (btn) {
        btn.addEventListener("click", () => {
          if (!state.goalBusy && goalDialog) {
            if (typeof goalDialog.close === "function") goalDialog.close();
            else goalDialog.removeAttribute("open");
          }
        });
      }
    }

    if (window.location.hash === "#dialogue") {
      openDialogue();
    }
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

  function applySnapshot(s, fetchedAt = 0) {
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
      if (
        s.dialogue &&
        !state.dialogueBusy &&
        !state.goalBusy &&
        fetchedAt >= state.dialogueChangedAt
      ) {
        renderDialogue(s.dialogue, { forceScroll: false });
      }
      if (s.approval) renderApprovals(s.approval);
    }
  }

  async function refreshNow(fromClick = false) {
    if (state.loading) return;
    state.loading = true;
    const btn = $("refresh-btn");
    if (btn) btn.classList.add("is-loading");
    try {
      const url = afterCursor
        ? `/api/status?after=${encodeURIComponent(afterCursor)}`
        : "/api/status";
      const fetchStartedAt = Date.now();
      const res = await fetch(url, { cache: "no-store" });
      if (!res.ok) throw new Error("snapshot unavailable");
      applySnapshot(await res.json(), fetchStartedAt);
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
  }
  if (crt) {
    const onMascotClick = () => {
      if (isLan) {
        state.cheerIdx = (state.cheerIdx + 1) % CHEERS.length;
        reactMascot(CHEERS[state.cheerIdx], true);
      } else if ($("dialogue-drawer")?.open) {
        closeDialogue();
      } else {
        openDialogue();
      }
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
    const initialTab = document.querySelector(".hw-tab.is-active");
    if (initialTab && initialTab.dataset.tab) state.tab = initialTab.dataset.tab;
    if (board && !afterCursor && state.tab === "issues") state.tab = "swarm";
  }
  setupDialogue();
  setupApprovals();
  applySimMode("after", false);
  syncAnimationToggle();
  syncAutoRefresh();
  switchTab(state.tab);
})();
