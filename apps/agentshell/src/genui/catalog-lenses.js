/**
 * MinOS AgentShell — Fast-Path (<16ms) Typed Catalog Whiteboard Renderer
 *
 * Pure ES module, zero external dependencies, zero `innerHTML` (XSS-immune by construction).
 * Renders `todo`, `emails`, `chart`, `pdf`, and `diff` catalog lenses inside a 2-column
 * masonry whiteboard with pointer drag-to-reorder cards.
 */

const SVG_NS = "http://www.w3.org/2000/svg";

/** In-memory card ordering & interactive quick-edit state preserved across snapshot ticks. */
const cardOrderRegistry = new Map();
const pdfToggleRegistry = new Map();
const diffModeRegistry = new Map();

function el(doc, tag, attrs = null, ...children) {
  const node = doc.createElement(tag);
  applyAttrs(node, attrs, false);
  appendChildren(doc, node, children);
  return node;
}

function svg(doc, tag, attrs = null, ...children) {
  const node =
    typeof doc.createElementNS === "function"
      ? doc.createElementNS(SVG_NS, tag)
      : doc.createElement(tag);
  applyAttrs(node, attrs, true);
  appendChildren(doc, node, children);
  return node;
}

function applyAttrs(node, attrs, isSvg) {
  if (!attrs) return;
  for (const [key, val] of Object.entries(attrs)) {
    if (val === undefined || val === null || val === false) continue;
    if (key === "className" || key === "class") {
      if (isSvg) {
        node.setAttribute("class", String(val));
      } else {
        node.className = String(val);
      }
    } else if (key === "dataset" && typeof val === "object") {
      for (const [dk, dv] of Object.entries(val)) {
        if (dv !== undefined && dv !== null) {
          node.dataset[dk] = String(dv);
        }
      }
    } else if (key === "style" && typeof val === "object") {
      for (const [sk, sv] of Object.entries(val)) {
        if (sv !== undefined && sv !== null) {
          node.style[sk] = String(sv);
        }
      }
    } else if (key.startsWith("on") && typeof val === "function") {
      const eventName = key.slice(2).toLowerCase();
      node.addEventListener(eventName, val);
    } else if (!isSvg && key in node && (key === "value" || key === "disabled" || key === "placeholder" || key === "type")) {
      node[key] = val;
    } else {
      node.setAttribute(key, val === true ? "" : String(val));
    }
  }
}

function appendChildren(doc, parent, children) {
  for (const child of children) {
    if (child === null || child === undefined || child === false) continue;
    if (Array.isArray(child)) {
      appendChildren(doc, parent, child);
    } else if (typeof child === "string" || typeof child === "number") {
      parent.appendChild(doc.createTextNode(String(child)));
    } else {
      parent.appendChild(child);
    }
  }
}

/**
 * Reorder two cards inside a whiteboard grid and persist the new order for `lensKey`.
 */
export function reorderWhiteboardCards(gridEl, draggedCardId, targetCardId, lensKey) {
  if (!gridEl || !draggedCardId || !targetCardId || draggedCardId === targetCardId) {
    return false;
  }
  const children = Array.from(gridEl.children || []);
  const fromIdx = children.findIndex((c) => c.dataset?.cardId === draggedCardId);
  const toIdx = children.findIndex((c) => c.dataset?.cardId === targetCardId);
  if (fromIdx < 0 || toIdx < 0 || fromIdx === toIdx) {
    return false;
  }

  const draggedNode = children[fromIdx];
  const targetNode = children[toIdx];
  if (fromIdx < toIdx) {
    const nextSibling = targetNode.nextSibling || null;
    gridEl.insertBefore(draggedNode, nextSibling);
  } else {
    gridEl.insertBefore(draggedNode, targetNode);
  }

  if (lensKey) {
    const updatedIds = Array.from(gridEl.children || [])
      .map((c) => c.dataset?.cardId)
      .filter(Boolean);
    cardOrderRegistry.set(lensKey, updatedIds);
  }
  return true;
}

function applySavedCardOrder(cards, lensKey) {
  const saved = lensKey ? cardOrderRegistry.get(lensKey) : null;
  if (!Array.isArray(saved) || saved.length === 0) {
    return cards;
  }
  const rank = new Map(saved.map((id, idx) => [id, idx]));
  return [...cards].sort((a, b) => {
    const ra = rank.has(a.id) ? rank.get(a.id) : 999;
    const rb = rank.has(b.id) ? rank.get(b.id) : 999;
    return ra - rb;
  });
}

function bindPointerDragReorder(doc, win, gridEl, lensKey) {
  let activeDrag = null;

  const clearDropHighlights = () => {
    for (const child of Array.from(gridEl.children || [])) {
      child.classList?.remove("genui-card--drop-target");
    }
  };

  const findCardAtPoint = (clientX, clientY, excludeCard) => {
    if (typeof doc.elementFromPoint === "function" && Number.isFinite(clientX) && Number.isFinite(clientY)) {
      const hit = doc.elementFromPoint(clientX, clientY);
      const card = hit?.closest?.(".genui-card");
      if (card && card !== excludeCard && card.parentNode === gridEl) {
        return card;
      }
    }
    for (const child of Array.from(gridEl.children || [])) {
      if (child === excludeCard || typeof child.getBoundingClientRect !== "function") continue;
      const rect = child.getBoundingClientRect();
      if (
        clientX >= rect.left &&
        clientX <= rect.right &&
        clientY >= rect.top &&
        clientY <= rect.bottom
      ) {
        return child;
      }
    }
    return null;
  };

  const onPointerMove = (ev) => {
    if (!activeDrag) return;
    clearDropHighlights();
    const targetCard = findCardAtPoint(ev.clientX, ev.clientY, activeDrag.cardEl);
    activeDrag.dropTargetId = targetCard?.dataset?.cardId || null;
    if (targetCard) {
      targetCard.classList?.add("genui-card--drop-target");
    }
  };

  const finishDrag = () => {
    if (!activeDrag) return;
    const { cardEl, cardId, dropTargetId } = activeDrag;
    cardEl.classList?.remove("genui-card--dragging");
    clearDropHighlights();
    if (dropTargetId && dropTargetId !== cardId) {
      reorderWhiteboardCards(gridEl, cardId, dropTargetId, lensKey);
    }
    activeDrag = null;
    win?.removeEventListener?.("pointermove", onPointerMove);
    win?.removeEventListener?.("pointerup", finishDrag);
    win?.removeEventListener?.("pointercancel", finishDrag);
  };

  const onGridPointerDown = (ev) => {
    const handle = ev.target?.closest?.(".genui-drag-handle");
    if (!handle) return;
    const cardEl = handle.closest?.(".genui-card");
    if (!cardEl || !cardEl.dataset?.cardId) return;

    if (typeof ev.preventDefault === "function") {
      ev.preventDefault();
    }
    activeDrag = {
      cardEl,
      cardId: cardEl.dataset.cardId,
      dropTargetId: null,
    };
    cardEl.classList?.add("genui-card--dragging");
    win?.addEventListener?.("pointermove", onPointerMove);
    win?.addEventListener?.("pointerup", finishDrag);
    win?.addEventListener?.("pointercancel", finishDrag);
  };

  gridEl.addEventListener("pointerdown", onGridPointerDown);

  return () => {
    finishDrag();
    gridEl.removeEventListener("pointerdown", onGridPointerDown);
  };
}

function createWhiteboardCard(doc, { id, title, span2 = false, headerRight = null, body = [] }) {
  const dragHandle = el(
    doc,
    "button",
    {
      type: "button",
      className: "genui-drag-handle",
      title: "Trascina per riordinare la scheda",
      "aria-label": `Riordina scheda ${title}`,
      dataset: { dragCard: id },
    },
    "⋮⋮"
  );

  const rightGroup = el(
    doc,
    "div",
    { className: "genui-action-row" },
    headerRight,
    dragHandle
  );

  const cardNode = el(
    doc,
    "section",
    {
      className: span2 ? "genui-card genui-card--span-2" : "genui-card",
      dataset: { cardId: id },
    },
    el(
      doc,
      "header",
      { className: "genui-card-header" },
      el(doc, "h4", { className: "genui-card-title" }, title),
      rightGroup
    ),
    ...body
  );

  return { id, node: cardNode };
}

function buildGhostSuggestionsBar(doc, suggestions, openCatalog) {
  return el(
    doc,
    "div",
    { className: "genui-ghost-bar", dataset: { role: "ghost-suggestions" } },
    el(doc, "span", { className: "genui-ghost-label" }, "Posso aprirti anche…"),
    suggestions.map(({ kind, label, icon }) =>
      el(
        doc,
        "button",
        {
          type: "button",
          className: "genui-ghost-chip",
          dataset: { suggestLens: kind },
          onClick: () => openCatalog(kind),
        },
        `${icon} ${label}`
      )
    )
  );
}

// ============================================================================
// 1. `todo` Catalog Lens
// ============================================================================

function buildTodoCards(doc, { bubble, lens, snapshot, rpc, openCatalog }) {
  const props = lens?.spec?.props || {};
  const allTasks = Array.isArray(snapshot?.tasks) ? snapshot.tasks : [];
  const targetBubbleId = props.filter_bubble || bubble?.bubble_id || lens?.bubble_id || null;
  const targetRoomId = bubble?.room_id || lens?.room_id || snapshot?.active_room_id || null;

  let tasks = targetBubbleId
    ? allTasks.filter((t) => t.bubble_id === targetBubbleId)
    : [];
  if (tasks.length === 0 && targetRoomId) {
    tasks = allTasks.filter((t) => t.room_id === targetRoomId);
  }
  if (tasks.length === 0 && Array.isArray(props.tasks)) {
    tasks = props.tasks;
  }

  const radius = 20;
  const circumference = Number((2 * Math.PI * radius).toFixed(2));

  const ringMeter = svg(doc, "circle", {
    className: "genui-ring-meter",
    cx: "26",
    cy: "26",
    r: String(radius),
    "stroke-dasharray": String(circumference),
    "stroke-dashoffset": String(circumference),
  });
  const headlineEl = el(doc, "div", { className: "genui-progress-headline" }, "0% completato");
  const subEl = el(doc, "div", { className: "genui-progress-sub" }, "");

  const localStatusMap = new Map(tasks.map((t) => [t.task_id, t.status || "todo"]));

  const refreshProgressRing = () => {
    const statuses = Array.from(localStatusMap.values());
    const total = statuses.length;
    const done = statuses.filter((s) => s === "done").length;
    const inProgress = statuses.filter((s) => s === "in_progress").length;
    const blocked = statuses.filter((s) => s === "blocked").length;
    const pct = total > 0 ? Math.round((done / total) * 100) : 0;
    const offset = Number((circumference * (1 - pct / 100)).toFixed(2));
    ringMeter.setAttribute("stroke-dashoffset", String(offset));
    headlineEl.textContent = `${pct}% completato (${done}/${total})`;
    subEl.textContent = `${inProgress} in corso · ${blocked} bloccati · ${Math.max(0, total - done - inProgress - blocked)} da fare`;
  };
  refreshProgressRing();

  const progressCard = createWhiteboardCard(doc, {
    id: "todo-progress",
    title: "◎ Stato Avanzamento",
    body: [
      el(
        doc,
        "div",
        { className: "genui-progress-pill" },
        svg(
          doc,
          "svg",
          { className: "genui-ring-svg", viewBox: "0 0 52 52", "aria-hidden": "true" },
          svg(doc, "circle", {
            className: "genui-ring-track",
            cx: "26",
            cy: "26",
            r: String(radius),
          }),
          ringMeter
        ),
        el(doc, "div", { className: "genui-progress-meta" }, headlineEl, subEl)
      ),
    ],
  });

  const statusGlyph = (status) => {
    if (status === "done") return "✓";
    if (status === "in_progress") return "◐";
    if (status === "blocked") return "!";
    return "";
  };

  const taskRows = tasks.map((task) => {
    const checkEl = el(
      doc,
      "span",
      { className: "genui-task-check" },
      statusGlyph(task.status)
    );
    const rowBtn = el(
      doc,
      "button",
      {
        type: "button",
        className: "genui-task-item",
        dataset: {
          taskId: task.task_id,
          status: task.status || "todo",
        },
        onClick: async () => {
          const current = localStatusMap.get(task.task_id) || "todo";
          const next = current === "done" ? "todo" : "done";
          localStatusMap.set(task.task_id, next);
          rowBtn.dataset.status = next;
          checkEl.textContent = statusGlyph(next);
          refreshProgressRing();
          if (typeof rpc === "function" && task.task_id) {
            try {
              await rpc("minosd.task.toggle", { task_id: task.task_id });
            } catch {
              // Revert optimistic state on error
              localStatusMap.set(task.task_id, current);
              rowBtn.dataset.status = current;
              checkEl.textContent = statusGlyph(current);
              refreshProgressRing();
            }
          }
        },
      },
      checkEl,
      el(
        doc,
        "span",
        { className: "genui-task-body" },
        el(doc, "span", { className: "genui-task-title" }, task.title || "Task"),
        task.notes ? el(doc, "span", { className: "genui-task-notes" }, task.notes) : null
      ),
      el(
        doc,
        "span",
        {
          className: "genui-badge",
          dataset: { priority: task.priority || "normal" },
        },
        task.priority || "normal"
      )
    );
    return rowBtn;
  });

  const newTaskInput = el(doc, "input", {
    type: "text",
    className: "genui-input",
    placeholder: "Aggiungi nuova azione rapida…",
    "aria-label": "Nuova azione",
  });

  const addTaskForm = el(
    doc,
    "form",
    {
      className: "genui-inline-form",
      onSubmit: async (ev) => {
        if (typeof ev.preventDefault === "function") ev.preventDefault();
        const title = String(newTaskInput.value || "").trim();
        if (!title || typeof rpc !== "function") return;
        newTaskInput.value = "";
        await rpc("minosd.task.upsert", {
          bubble_id: targetBubbleId,
          room_id: targetRoomId,
          title,
          status: "todo",
          priority: "normal",
        });
      },
    },
    newTaskInput,
    el(doc, "button", { type: "submit", className: "genui-btn" }, "+ Aggiungi")
  );

  const tasksCard = createWhiteboardCard(doc, {
    id: "todo-list",
    title: "✓ Azioni & Checklist",
    body: [
      el(
        doc,
        "div",
        { className: "genui-task-list" },
        taskRows.length > 0
          ? taskRows
          : el(
              doc,
              "div",
              { className: "genui-task-notes" },
              "Nessuna azione attiva in questa bolla."
            )
      ),
      addTaskForm,
    ],
  });

  const ghostCard = createWhiteboardCard(doc, {
    id: "todo-suggestions",
    title: "✦ Lenti Correlate",
    span2: true,
    body: [
      buildGhostSuggestionsBar(
        doc,
        [
          { kind: "emails", label: "Email", icon: "✉" },
          { kind: "chart", label: "Grafico", icon: "📈" },
          { kind: "pdf", label: "PDF", icon: "📄" },
        ],
        openCatalog
      ),
    ],
  });

  return [progressCard, tasksCard, ghostCard];
}

// ============================================================================
// 2. `emails` Catalog Lens
// ============================================================================

function buildEmailsCards(doc, { bubble, lens, rpc, openCatalog }) {
  const props = lens?.spec?.props || {};
  const rawMessages = Array.isArray(props.messages) && props.messages.length > 0
    ? props.messages
    : [
        {
          id: "em-default-1",
          channel: "mail",
          from: "Davide Conti <alex@example.com>",
          subject: "Allineamento milestone QueryEngine & SLA Q1",
          snippet: "Ho allegato il PDF con i benchmark p99 e la checklist di rilascio.",
          priority: "high",
        },
        {
          id: "em-default-2",
          channel: "teams",
          from: "Elena Rostova · Workspace Engineering",
          subject: "Canale #architettura-q1",
          snippet: "Confermo che l'isolamento SEP-1865 views.localhost è attivo in staging.",
          priority: "normal",
        },
      ];

  const normalizedMessages = rawMessages.map((m, idx) => {
    const inferredChannel =
      m.channel ||
      (idx > 0 && String(m.snippet || "").toLowerCase().includes("views.localhost")
        ? "teams"
        : "mail");
    return {
      id: m.id || `msg-${idx}`,
      channel: String(inferredChannel).toLowerCase() === "teams" ? "teams" : "mail",
      from: m.from || "Contatto",
      subject: m.subject || "Conversazione",
      snippet: m.snippet || m.body || "",
      priority: m.priority || "normal",
    };
  });

  // Ensure unified Mail + Teams visibility when props only supplied email items
  if (!normalizedMessages.some((m) => m.channel === "teams")) {
    normalizedMessages.push({
      id: "teams-sync-1",
      channel: "teams",
      from: "Teams · #workspace-release",
      subject: "Ping rapido pre-call",
      snippet: "Ricordiamoci di allegare il grafico p95 aggiornato prima di inviare la risposta.",
      priority: "normal",
    });
  }

  const threadCard = createWhiteboardCard(doc, {
    id: "emails-thread",
    title: "✉ Conversazioni Unificate (Mail + Teams)",
    headerRight: props.unread_count
      ? el(
          doc,
          "span",
          { className: "genui-badge", dataset: { priority: "high" } },
          `${props.unread_count} non lette`
        )
      : null,
    body: [
      el(
        doc,
        "div",
        { className: "genui-message-list" },
        normalizedMessages.map((msg) =>
          el(
            doc,
            "article",
            { className: "genui-message-card", dataset: { messageId: msg.id } },
            el(
              doc,
              "div",
              { className: "genui-message-meta" },
              el(doc, "span", null, msg.from),
              el(
                doc,
                "span",
                { className: "genui-channel-pill", dataset: { channel: msg.channel } },
                msg.channel === "teams" ? "Teams" : "Mail"
              )
            ),
            el(doc, "div", { className: "genui-message-subject" }, msg.subject),
            el(doc, "div", { className: "genui-message-snippet" }, msg.snippet)
          )
        )
      ),
    ],
  });

  const defaultDraft =
    props.draft ||
    "Ciao Davide,\n\nConfermo i nuovi numeri QueryEngine: p95 sceso a 14.6 ms (-34% rispetto al target SLA) con verifica completata a pagina 3 del PDF.\n\nUn saluto,";
  const draftInput = el(doc, "textarea", {
    className: "genui-textarea",
    "aria-label": "Bozza di risposta",
    value: defaultDraft,
  });
  draftInput.textContent = defaultDraft;

  const statusNote = el(doc, "span", { className: "genui-task-notes" }, "Pronta per revisione");
  const sendBtn = el(
    doc,
    "button",
    {
      type: "button",
      className: "genui-btn genui-btn--primary",
      dataset: { action: "send-draft" },
      onClick: async () => {
        const body = String(draftInput.value || draftInput.textContent || "").trim();
        if (!body) return;
        statusNote.textContent = "Invio richiesto alla bolla…";
        if (typeof rpc === "function" && bubble?.bubble_id) {
          await rpc("minosd.bubble.send", {
            bubble_id: bubble.bubble_id,
            prompt: `Invia ora la bozza di risposta email:\n\n${body}`,
          });
          statusNote.textContent = "✓ Passata al gate di invio";
        }
      },
    },
    "Invia ora"
  );

  const draftCard = createWhiteboardCard(doc, {
    id: "emails-draft",
    title: "✎ Bozza Risposta Live",
    headerRight: statusNote,
    body: [
      el(
        doc,
        "div",
        { className: "genui-task-notes" },
        `A: ${normalizedMessages[0]?.from || "alex@example.com"}`
      ),
      draftInput,
      el(
        doc,
        "div",
        { className: "genui-action-row" },
        sendBtn,
        el(
          doc,
          "button",
          {
            type: "button",
            className: "genui-btn",
            dataset: { action: "open-pdf" },
            onClick: () => openCatalog("pdf"),
          },
          "Apri PDF"
        ),
        el(
          doc,
          "button",
          {
            type: "button",
            className: "genui-btn",
            dataset: { action: "show-chart" },
            onClick: () => openCatalog("chart"),
          },
          "Mostra grafico"
        )
      ),
    ],
  });

  return [threadCard, draftCard];
}

// ============================================================================
// 3. `chart` Catalog Lens
// ============================================================================

function buildChartCards(doc, { bubble, lens, rpc, openCatalog }) {
  const props = lens?.spec?.props || {};
  const unit = typeof props.unit === "string" ? props.unit : "ms";
  const labels =
    Array.isArray(props.labels) && props.labels.length > 0
      ? props.labels.map(String)
      : ["W1", "W2", "W3", "W4"];
  const rawSeries =
    Array.isArray(props.series) && props.series.length > 0
      ? props.series
      : [
          { name: "Target SLA", values: [25.0, 25.0, 20.0, 20.0] },
          { name: "Measured p95", values: [22.4, 19.8, 17.1, 14.6] },
        ];

  const series = rawSeries.map((s, idx) => ({
    name: s.name || `Serie ${idx + 1}`,
    values: Array.isArray(s.values) ? s.values.map((v) => Number(v) || 0) : [],
    isBaseline:
      idx === 0 && rawSeries.length > 1
        ? /target|baseline|sla/i.test(String(s.name || ""))
        : /baseline|target/i.test(String(s.name || "")),
  }));

  // Ensure at least one primary series and identify baseline vs primary
  const primaryIdx = series.findIndex((s) => !s.isBaseline);
  const activeIdx = primaryIdx >= 0 ? primaryIdx : 0;

  const allValues = series.flatMap((s) => s.values);
  const maxVal = Math.max(1, ...allValues) * 1.12;
  const minVal = Math.min(0, ...allValues);
  const span = Math.max(1e-6, maxVal - minVal);

  const width = 620;
  const height = 220;
  const padLeft = 44;
  const padRight = 22;
  const padTop = 18;
  const padBottom = 34;
  const plotW = width - padLeft - padRight;
  const plotH = height - padTop - padBottom;

  const xFor = (i, count) =>
    count <= 1 ? padLeft + plotW / 2 : Number((padLeft + (i / (count - 1)) * plotW).toFixed(1));
  const yFor = (val) =>
    Number((padTop + plotH - ((val - minVal) / span) * plotH).toFixed(1));

  const gradId = `genui-grad-${(lens?.lens_id || "chart").replace(/[^a-zA-Z0-9_-]/g, "")}`;
  const tooltipEl = el(
    doc,
    "div",
    { className: "genui-chart-tooltip", dataset: { role: "chart-tooltip" } },
    `${series[activeIdx]?.name || "Serie"}: passa sui punti per dettagli`
  );

  const gridLines = [0, 0.5, 1].map((ratio) => {
    const y = Number((padTop + plotH * (1 - ratio)).toFixed(1));
    const tickVal = (minVal + span * ratio).toFixed(1);
    return svg(
      doc,
      "g",
      null,
      svg(doc, "line", {
        x1: String(padLeft),
        y1: String(y),
        x2: String(width - padRight),
        y2: String(y),
        stroke: "rgba(155, 167, 184, 0.18)",
        "stroke-dasharray": "3 3",
      }),
      svg(
        doc,
        "text",
        {
          x: String(padLeft - 8),
          y: String(y + 4),
          "text-anchor": "end",
          fill: "currentColor",
          "font-size": "10",
          opacity: "0.65",
        },
        `${tickVal}`
      )
    );
  });

  const xLabels = labels.map((lbl, idx) =>
    svg(
      doc,
      "text",
      {
        x: String(xFor(idx, labels.length)),
        y: String(height - 10),
        "text-anchor": "middle",
        fill: "currentColor",
        "font-size": "11",
        opacity: "0.75",
      },
      lbl
    )
  );

  const seriesLayers = series.map((s, sIdx) => {
    const pts = s.values.map((v, i) => ({
      x: xFor(i, Math.max(labels.length, s.values.length)),
      y: yFor(v),
      val: v,
      label: labels[i] || `#${i + 1}`,
    }));
    if (pts.length === 0) return null;

    const lineD = pts.map((p, i) => `${i === 0 ? "M" : "L"} ${p.x} ${p.y}`).join(" ");
    const isPrimary = sIdx === activeIdx;
    const strokeColor = isPrimary ? "var(--genui-accent, #38BDF8)" : "var(--genui-accent-secondary, #A78BFA)";

    let areaPath = null;
    if (isPrimary && pts.length > 1) {
      const baselineY = padTop + plotH;
      const areaD = `${lineD} L ${pts[pts.length - 1].x} ${baselineY} L ${pts[0].x} ${baselineY} Z`;
      areaPath = svg(doc, "path", {
        d: areaD,
        fill: `url(#${gradId})`,
      });
    }

    const linePath = svg(doc, "path", {
      d: lineD,
      fill: "none",
      stroke: strokeColor,
      "stroke-width": isPrimary ? "2.6" : "2",
      "stroke-dasharray": isPrimary ? undefined : "6 4",
      "stroke-linecap": "round",
      "stroke-linejoin": "round",
    });

    const dots = pts.map((p) =>
      svg(doc, "circle", {
        cx: String(p.x),
        cy: String(p.y),
        r: isPrimary ? "4.5" : "3.5",
        fill: strokeColor,
        stroke: "#0b0e14",
        "stroke-width": "1.5",
        tabindex: "0",
        dataset: {
          seriesName: s.name,
          pointLabel: p.label,
          pointValue: `${p.val} ${unit}`.trim(),
        },
        onMouseEnter: () => {
          tooltipEl.textContent = `${s.name} · ${p.label}: ${p.val} ${unit}`.trim();
        },
        onFocus: () => {
          tooltipEl.textContent = `${s.name} · ${p.label}: ${p.val} ${unit}`.trim();
        },
      })
    );

    return svg(doc, "g", { dataset: { seriesIndex: sIdx } }, areaPath, linePath, ...dots);
  });

  const chartSvg = svg(
    doc,
    "svg",
    {
      className: "genui-chart-svg",
      viewBox: `0 0 ${width} ${height}`,
      role: "img",
      "aria-label": lens?.title || "Grafico multi-serie",
    },
    svg(
      doc,
      "defs",
      null,
      svg(
        doc,
        "linearGradient",
        { id: gradId, x1: "0", y1: "0", x2: "0", y2: "1" },
        svg(doc, "stop", { offset: "0%", "stop-color": "#38BDF8", "stop-opacity": "0.36" }),
        svg(doc, "stop", { offset: "100%", "stop-color": "#38BDF8", "stop-opacity": "0.0" })
      )
    ),
    ...gridLines,
    ...xLabels,
    ...seriesLayers
  );

  const attachBtn = el(
    doc,
    "button",
    {
      type: "button",
      className: "genui-btn genui-btn--primary",
      dataset: { action: "attach-chart" },
      onClick: async () => {
        attachBtn.textContent = "✓ Allegato alla bozza";
        if (typeof rpc === "function" && bubble?.bubble_id) {
          await rpc("minosd.lens.update_context", {
            bubble_id: bubble.bubble_id,
            context: {
              attached_chart: {
                lens_id: lens?.lens_id,
                title: lens?.title || "Grafico",
                unit,
                labels,
                series,
              },
            },
          });
        }
      },
    },
    "Allega alla bozza"
  );

  const legendEl = el(
    doc,
    "div",
    { className: "genui-chart-legend" },
    series.map((s, idx) =>
      el(
        doc,
        "span",
        { className: "genui-legend-item" },
        el(doc, "span", {
          className: "genui-legend-swatch",
          style: {
            background: idx === activeIdx ? "var(--genui-accent, #38BDF8)" : "var(--genui-accent-secondary, #A78BFA)",
          },
        }),
        `${s.name}${idx !== activeIdx ? " (baseline)" : ""}`
      )
    )
  );

  const chartCard = createWhiteboardCard(doc, {
    id: "chart-main",
    title: `📈 ${lens?.title || "Telemetria & Confronto Baseline"}`,
    span2: true,
    headerRight: attachBtn,
    body: [
      el(doc, "div", { className: "genui-chart-stage" }, chartSvg, tooltipEl),
      legendEl,
    ],
  });

  const primaryVals = series[activeIdx]?.values || [0];
  const latest = primaryVals[primaryVals.length - 1] ?? 0;
  const first = primaryVals[0] ?? latest;
  const deltaPct = first !== 0 ? (((latest - first) / Math.abs(first)) * 100).toFixed(1) : "0.0";

  const kpiCard = createWhiteboardCard(doc, {
    id: "chart-kpis",
    title: "◈ Sintesi Metriche",
    body: [
      el(
        doc,
        "div",
        { className: "genui-progress-headline" },
        `${latest} ${unit}`.trim()
      ),
      el(
        doc,
        "div",
        { className: "genui-progress-sub" },
        `Variazione periodo: ${Number(deltaPct) > 0 ? `+${deltaPct}` : deltaPct}%`
      ),
    ],
  });

  const navCard = createWhiteboardCard(doc, {
    id: "chart-related",
    title: "✦ Azioni Rapide",
    body: [
      buildGhostSuggestionsBar(
        doc,
        [
          { kind: "emails", label: "Email", icon: "✉" },
          { kind: "pdf", label: "PDF", icon: "📄" },
        ],
        openCatalog
      ),
    ],
  });

  return [chartCard, kpiCard, navCard];
}

// ============================================================================
// 4. `pdf` Catalog Lens
// ============================================================================

function buildPdfCards(doc, { bubble, lens, rpc, lensKey }) {
  const props = lens?.spec?.props || {};
  const rid = props.rid || "ux://me/home/workspace/docs/System-Q1-Architecture.pdf";
  const basePages = Number(props.pages) || 12;
  const activePage = Number(props.active_page) || 3;
  const highlights =
    Array.isArray(props.highlights) && props.highlights.length > 0
      ? props.highlights
      : [
          "Sezione 3: Latenza QueryEngine < 15ms p95 su cluster ibrido",
          "Sezione 5: Isolamento SEP-1865 views.localhost attivo per lenti MCP",
        ];

  const toggles = pdfToggleRegistry.get(lensKey) || {
    highlightCritical: Boolean(props.highlight_critical),
    compressForEmail: Boolean(props.compress_for_email),
    removeBlankPage: Boolean(props.remove_blank_page),
    quickSignature: Boolean(props.quick_signature),
  };
  pdfToggleRegistry.set(lensKey, toggles);

  const paperHost = el(doc, "div", null);

  const renderPaperSheet = () => {
    const totalPages = Math.max(1, toggles.removeBlankPage ? basePages - 1 : basePages);
    const sizeLabel = toggles.compressForEmail ? "420 KB (compresso)" : "2.8 MB";

    const lines = highlights.map((lineText, idx) =>
      el(
        doc,
        "div",
        {
          className:
            idx === 0 && toggles.highlightCritical
              ? "genui-pdf-line genui-pdf-line--critical"
              : "genui-pdf-line",
        },
        lineText
      )
    );

    const sheet = el(
      doc,
      "div",
      { className: "genui-pdf-paper", dataset: { role: "pdf-sheet" } },
      el(
        doc,
        "div",
        { className: "genui-pdf-header" },
        el(doc, "span", null, rid),
        el(doc, "span", null, `Pag. ${Math.min(activePage, totalPages)}/${totalPages} · ${sizeLabel}`)
      ),
      el(doc, "h4", { className: "genui-pdf-title" }, lens?.title || "Documento PDF"),
      ...lines,
      toggles.quickSignature
        ? el(
            doc,
            "div",
            { className: "genui-pdf-signature", dataset: { role: "pdf-signature" } },
            el(doc, "span", null, "✍ Firmato digitalmente · MinOS UXP Key"),
            el(doc, "span", null, "Verificato")
          )
        : null
    );
    paperHost.replaceChildren(sheet);
  };
  renderPaperSheet();

  const toggleDefs = [
    { key: "highlightCritical", label: "Evidenzia riga critica" },
    { key: "compressForEmail", label: "Comprimi per email" },
    { key: "removeBlankPage", label: "Rimuovi pagina vuota" },
    { key: "quickSignature", label: "Apponi firma rapida" },
  ];

  const toggleButtons = toggleDefs.map(({ key, label }) => {
    const stateIndicator = el(doc, "span", null, toggles[key] ? "ON" : "OFF");
    const btn = el(
      doc,
      "button",
      {
        type: "button",
        className: "genui-toggle-btn",
        "aria-pressed": toggles[key] ? "true" : "false",
        dataset: { pdfToggle: key },
        onClick: async () => {
          toggles[key] = !toggles[key];
          btn.setAttribute("aria-pressed", toggles[key] ? "true" : "false");
          stateIndicator.textContent = toggles[key] ? "ON" : "OFF";
          renderPaperSheet();
          if (typeof rpc === "function" && bubble?.bubble_id) {
            await rpc("minosd.lens.update_context", {
              bubble_id: bubble.bubble_id,
              context: {
                pdf_rid: rid,
                pdf_quick_edits: { ...toggles },
              },
            });
          }
        },
      },
      el(doc, "span", null, label),
      stateIndicator
    );
    return btn;
  });

  const paperCard = createWhiteboardCard(doc, {
    id: "pdf-preview",
    title: "📄 Anteprima Foglio",
    body: [paperHost],
  });

  const controlsCard = createWhiteboardCard(doc, {
    id: "pdf-quick-edits",
    title: "⚡ Modifiche Rapide PDF",
    body: [el(doc, "div", { className: "genui-toggle-list" }, toggleButtons)],
  });

  return [paperCard, controlsCard];
}

// ============================================================================
// 5. `diff` Catalog Lens
// ============================================================================

function parseUnifiedPatch(rawPatch) {
  const lines = String(rawPatch || "").split("\n");
  let oldLine = 1;
  let newLine = 1;
  let additions = 0;
  let deletions = 0;
  const parsed = [];

  for (const line of lines) {
    if (line.startsWith("+++") || line.startsWith("---")) continue;
    if (line.startsWith("@@")) {
      const match = /@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/.exec(line);
      if (match) {
        oldLine = Number.parseInt(match[1], 10);
        newLine = Number.parseInt(match[2], 10);
      }
      parsed.push({ kind: "hunk", sign: "@@", oldNo: "", newNo: "", text: line });
    } else if (line.startsWith("+")) {
      additions += 1;
      parsed.push({
        kind: "add",
        sign: "+",
        oldNo: "",
        newNo: String(newLine++),
        text: line.slice(1),
      });
    } else if (line.startsWith("-")) {
      deletions += 1;
      parsed.push({
        kind: "del",
        sign: "-",
        oldNo: String(oldLine++),
        newNo: "",
        text: line.slice(1),
      });
    } else {
      const content = line.startsWith(" ") ? line.slice(1) : line;
      parsed.push({
        kind: "ctx",
        sign: " ",
        oldNo: String(oldLine++),
        newNo: String(newLine++),
        text: content,
      });
    }
  }

  return { rows: parsed, additions, deletions };
}

function buildDiffCards(doc, { bubble, lens, rpc, lensKey }) {
  const props = lens?.spec?.props || {};
  const filePath = props.file || props.path || "crates/minosd/src/server.rs";
  const defaultPatch =
    "@@ -14,4 +14,6 @@\n" +
    " const DEFAULT_PORT = 4319;\n" +
    "-const ALLOW_UNVERIFIED_ORIGIN = true;\n" +
    "+const ALLOW_UNVERIFIED_ORIGIN = false;\n" +
    "+const REQUIRE_SEP1865_HOST_CHECK = true;\n" +
    " export { DEFAULT_PORT };";

  const rawPatch = props.patch || props.diff || defaultPatch;
  const { rows, additions, deletions } = parseUnifiedPatch(rawPatch);

  let viewMode = diffModeRegistry.get(lensKey) || (props.mode === "split" ? "split" : "unified");
  const diffStage = el(doc, "div", null);

  const renderDiffRows = () => {
    if (viewMode === "split") {
      const leftRows = rows
        .filter((r) => r.kind !== "add")
        .map((r) =>
          el(
            doc,
            "div",
            { className: "genui-diff-row", dataset: { kind: r.kind } },
            el(doc, "span", { className: "genui-diff-lineno" }, r.oldNo),
            el(doc, "span", null, r.sign),
            el(doc, "span", null, r.text)
          )
        );
      const rightRows = rows
        .filter((r) => r.kind !== "del")
        .map((r) =>
          el(
            doc,
            "div",
            { className: "genui-diff-row", dataset: { kind: r.kind } },
            el(doc, "span", { className: "genui-diff-lineno" }, r.newNo),
            el(doc, "span", null, r.sign),
            el(doc, "span", null, r.text)
          )
        );
      diffStage.replaceChildren(
        el(
          doc,
          "div",
          { className: "genui-diff-split", dataset: { diffMode: "split" } },
          el(doc, "div", { className: "genui-diff-pane" }, leftRows),
          el(doc, "div", { className: "genui-diff-pane" }, rightRows)
        )
      );
    } else {
      const unifiedRows = rows.map((r) =>
        el(
          doc,
          "div",
          { className: "genui-diff-row", dataset: { kind: r.kind } },
          el(doc, "span", { className: "genui-diff-lineno" }, r.newNo || r.oldNo),
          el(doc, "span", null, r.sign),
          el(doc, "span", null, r.text)
        )
      );
      diffStage.replaceChildren(
        el(
          doc,
          "div",
          { className: "genui-diff-lines", dataset: { diffMode: "unified" } },
          unifiedRows
        )
      );
    }
  };
  renderDiffRows();

  const modeBtn = el(
    doc,
    "button",
    {
      type: "button",
      className: "genui-btn",
      dataset: { action: "toggle-diff-mode" },
      onClick: () => {
        viewMode = viewMode === "unified" ? "split" : "unified";
        diffModeRegistry.set(lensKey, viewMode);
        modeBtn.textContent = viewMode === "unified" ? "Vista affiancata" : "Vista unificata";
        renderDiffRows();
      },
    },
    viewMode === "unified" ? "Vista affiancata" : "Vista unificata"
  );

  const diffCard = createWhiteboardCard(doc, {
    id: "diff-patch",
    title: `± Patch Review · ${filePath}`,
    span2: true,
    headerRight: modeBtn,
    body: [
      el(
        doc,
        "div",
        { className: "genui-diff-container" },
        el(
          doc,
          "div",
          { className: "genui-diff-filebar" },
          el(doc, "span", null, filePath),
          el(
            doc,
            "span",
            { className: "genui-diff-stats" },
            el(doc, "span", { className: "genui-diff-stat-add" }, `+${additions}`),
            el(doc, "span", { className: "genui-diff-stat-del" }, `-${deletions}`)
          )
        ),
        diffStage
      ),
    ],
  });

  const actionCard = createWhiteboardCard(doc, {
    id: "diff-actions",
    title: "✓ Revisione Modifiche",
    span2: true,
    body: [
      el(
        doc,
        "div",
        { className: "genui-action-row" },
        el(
          doc,
          "button",
          {
            type: "button",
            className: "genui-btn genui-btn--primary",
            onClick: async () => {
              if (typeof rpc === "function" && bubble?.bubble_id) {
                await rpc("minosd.bubble.send", {
                  bubble_id: bubble.bubble_id,
                  prompt: `Approva ed esegui verifica della patch su ${filePath} (+${additions}/-${deletions}).`,
                });
              }
            },
          },
          "Approva patch"
        ),
        el(
          doc,
          "button",
          {
            type: "button",
            className: "genui-btn",
            onClick: async () => {
              if (typeof rpc === "function" && bubble?.bubble_id) {
                await rpc("minosd.bubble.send", {
                  bubble_id: bubble.bubble_id,
                  prompt: `Richiedi approfondimento sulle modifiche in ${filePath}.`,
                });
              }
            },
          },
          "Chiedi dettagli"
        )
      ),
    ],
  });

  return [diffCard, actionCard];
}

// ============================================================================
// Public Catalog Whiteboard Entrypoint
// ============================================================================

const CATALOG_LABELS = Object.freeze({
  todo: "Checklist",
  emails: "Mail & Teams",
  chart: "Telemetria",
  pdf: "Documento PDF",
  diff: "Diff & Patch",
});

/**
 * Render a Fast-Path Typed Catalog Lens into `container` and return a cleanup callback.
 */
export function renderCatalogLens({
  container,
  bubble = null,
  lens,
  snapshot = null,
  rpc = null,
  onOpenCatalogLens = null,
  doc = globalThis.document,
  win = globalThis.window || globalThis,
}) {
  if (!container || !doc) {
    return () => {};
  }

  const catalogKind = String(lens?.spec?.catalog_kind || "todo").toLowerCase();
  const lensKey =
    lens?.lens_id || `${bubble?.bubble_id || snapshot?.active_room_id || "room"}:${catalogKind}`;

  const openCatalog = (targetKind) => {
    if (typeof onOpenCatalogLens === "function") {
      onOpenCatalogLens(targetKind);
      return;
    }
    if (typeof rpc === "function") {
      void rpc("minosd.lens.open", {
        bubble_id: bubble?.bubble_id || lens?.bubble_id || undefined,
        room_id: bubble?.room_id || lens?.room_id || snapshot?.active_room_id || undefined,
        target: {
          kind: "catalog",
          catalog_kind: targetKind,
          props: {},
        },
      });
    }
  };

  let rawCards;
  switch (catalogKind) {
    case "emails":
      rawCards = buildEmailsCards(doc, { bubble, lens, snapshot, rpc, openCatalog, lensKey });
      break;
    case "chart":
      rawCards = buildChartCards(doc, { bubble, lens, snapshot, rpc, openCatalog, lensKey });
      break;
    case "pdf":
      rawCards = buildPdfCards(doc, { bubble, lens, snapshot, rpc, openCatalog, lensKey });
      break;
    case "diff":
      rawCards = buildDiffCards(doc, { bubble, lens, snapshot, rpc, openCatalog, lensKey });
      break;
    case "todo":
    default:
      rawCards = buildTodoCards(doc, { bubble, lens, snapshot, rpc, openCatalog, lensKey });
      break;
  }

  const orderedCards = applySavedCardOrder(rawCards, lensKey);

  const gridEl = el(
    doc,
    "div",
    {
      className: "genui-whiteboard-grid",
      dataset: { catalogKind, lensKey },
    },
    orderedCards.map((c) => c.node)
  );

  const root = el(
    doc,
    "div",
    {
      className: "genui-lens-root",
      dataset: { lensKind: "catalog", catalogKind },
    },
    el(
      doc,
      "div",
      { className: "genui-lens-toolbar" },
      el(
        doc,
        "div",
        { className: "genui-lens-title-group" },
        el(
          doc,
          "span",
          { className: "genui-kind-badge" },
          CATALOG_LABELS[catalogKind] || catalogKind
        ),
        el(
          doc,
          "h3",
          { className: "genui-lens-heading" },
          lens?.title || CATALOG_LABELS[catalogKind] || "Catalog Lens"
        )
      )
    ),
    gridEl
  );

  const detachDrag = bindPointerDragReorder(doc, win, gridEl, lensKey);
  container.replaceChildren(root);

  return () => {
    detachDrag();
  };
}
