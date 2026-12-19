/**
 * MinOS AgentShell — OS-Trusted Approval Gate Renderer (`src/genui/approval-gate.js`)
 *
 * Renders high-visibility `ApprovalGate` consent cards strictly inside the trusted
 * host DOM (outside any guest SEP-1865 `<iframe>`) so unprivileged agents and MCP Apps
 * can never read `confirm_token`, spoof chrome, or synthesize clicks.
 */

function createEl(doc, tag, attrs = null, ...children) {
  const node = doc.createElement(tag);
  if (attrs) {
    for (const [key, val] of Object.entries(attrs)) {
      if (val === undefined || val === null || val === false) continue;
      if (key === "className" || key === "class") {
        node.className = String(val);
      } else if (key === "dataset" && typeof val === "object") {
        for (const [dk, dv] of Object.entries(val)) {
          if (dv !== undefined && dv !== null) {
            node.dataset[dk] = String(dv);
          }
        }
      } else if (key.startsWith("on") && typeof val === "function") {
        node.addEventListener(key.slice(2).toLowerCase(), val);
      } else if (key === "disabled") {
        node.disabled = Boolean(val);
        if (val) node.setAttribute("disabled", "");
      } else {
        node.setAttribute(key, val === true ? "" : String(val));
      }
    }
  }
  for (const child of children.flat()) {
    if (child === null || child === undefined || child === false) continue;
    if (typeof child === "string" || typeof child === "number") {
      node.appendChild(doc.createTextNode(String(child)));
    } else {
      node.appendChild(child);
    }
  }
  return node;
}

function formatRemainingCountdown(expiresAtMs, nowMs) {
  if (!Number.isFinite(expiresAtMs) || expiresAtMs <= 0) {
    return { expired: false, label: "In attesa di conferma" };
  }
  const remainingMs = expiresAtMs - nowMs;
  if (remainingMs <= 0) {
    return { expired: true, label: "Scaduto" };
  }
  const totalSec = Math.ceil(remainingMs / 1000);
  if (totalSec < 60) {
    return { expired: false, label: `Scade tra ${totalSec}s` };
  }
  const mins = Math.floor(totalSec / 60);
  const secs = totalSec % 60;
  return {
    expired: false,
    label: `Scade tra ${mins}m ${String(secs).padStart(2, "0")}s`,
  };
}

function formatArgumentsPreview(preview) {
  if (preview === undefined || preview === null) {
    return "{}";
  }
  if (typeof preview === "string") {
    return preview;
  }
  try {
    return JSON.stringify(preview, null, 2);
  } catch {
    return String(preview);
  }
}

/**
 * Render OS-Trusted Approval Gate cards into `container`.
 *
 * @param {{
 *   container: HTMLElement,
 *   approvals: Array<object>,
 *   bubbleId?: string | null,
 *   rpc: (method: string, params: object) => Promise<any>,
 *   doc?: Document,
 *   nowFn?: () => number,
 * }} options
 * @returns {() => void} Cleanup callback stopping the live expiry countdown interval.
 */
export function renderApprovalGates({
  container,
  approvals = [],
  bubbleId = null,
  rpc,
  doc = globalThis.document,
  nowFn = () => Date.now(),
}) {
  if (!container || !doc) {
    return () => {};
  }

  // Guard: refuse to mount inside an untrusted guest iframe surface
  if (typeof container.closest === "function" && container.closest("iframe")) {
    throw new Error("Security invariant violation: ApprovalGate must never mount inside an iframe");
  }

  const pendingGates = (Array.isArray(approvals) ? approvals : []).filter((gate) => {
    if (!gate || typeof gate !== "object") return false;
    const status = String(gate.status || "pending").toLowerCase();
    if (status !== "pending") return false;
    if (bubbleId && gate.bubble_id && gate.bubble_id !== bubbleId) return false;
    return true;
  });

  if (pendingGates.length === 0) {
    container.replaceChildren();
    return () => {};
  }

  const countdownUpdaters = [];

  const cards = pendingGates.map((gate) => {
    const severity = String(gate.severity || "high").toLowerCase();
    const expiresAtMs = Number(gate.expires_at_ms) || 0;
    const initialCountdown = formatRemainingCountdown(expiresAtMs, nowFn());

    const countdownEl = createEl(
      doc,
      "span",
      {
        className: "genui-approval-countdown",
        dataset: { role: "approval-countdown" },
      },
      initialCountdown.label
    );

    const errorEl = createEl(doc, "div", {
      className: "genui-approval-error",
      dataset: { role: "approval-error" },
    });

    let resolving = false;
    const actionButtons = [];

    const setButtonsDisabled = (disabled) => {
      for (const btn of actionButtons) {
        btn.disabled = disabled;
        if (disabled) {
          btn.setAttribute("disabled", "");
        } else {
          btn.removeAttribute("disabled");
        }
      }
    };

    const resolveWith = async (decision) => {
      if (resolving || typeof rpc !== "function") return;
      resolving = true;
      errorEl.textContent = "";
      setButtonsDisabled(true);
      try {
        await rpc("minosd.approval.resolve", {
          approval_id: gate.approval_id,
          confirm_token: typeof gate.confirm_token === "string" ? gate.confirm_token : "",
          decision,
        });
        cardEl.dataset.resolvedDecision = decision;
      } catch (err) {
        resolving = false;
        setButtonsDisabled(false);
        errorEl.textContent = err?.message || String(err);
      }
    };

    const allowOnceBtn = createEl(
      doc,
      "button",
      {
        type: "button",
        className: "genui-btn genui-btn--allow-once",
        disabled: initialCountdown.expired,
        dataset: {
          decision: "allow_once",
          approvalId: gate.approval_id,
        },
        onClick: () => {
          void resolveWith("allow_once");
        },
      },
      "Allow Once"
    );

    const allowLeaseBtn = createEl(
      doc,
      "button",
      {
        type: "button",
        className: "genui-btn genui-btn--allow-lease",
        disabled: initialCountdown.expired,
        dataset: {
          decision: "allow_for_lease",
          approvalId: gate.approval_id,
        },
        onClick: () => {
          void resolveWith("allow_for_lease");
        },
      },
      "Allow for Session Lease"
    );

    const denyBtn = createEl(
      doc,
      "button",
      {
        type: "button",
        className: "genui-btn genui-btn--deny",
        dataset: {
          decision: "deny",
          approvalId: gate.approval_id,
        },
        onClick: () => {
          void resolveWith("deny");
        },
      },
      "Deny"
    );

    actionButtons.push(allowOnceBtn, allowLeaseBtn, denyBtn);

    countdownUpdaters.push((now) => {
      const next = formatRemainingCountdown(expiresAtMs, now);
      countdownEl.textContent = next.label;
      if (next.expired && !resolving) {
        allowOnceBtn.disabled = true;
        allowOnceBtn.setAttribute("disabled", "");
        allowLeaseBtn.disabled = true;
        allowLeaseBtn.setAttribute("disabled", "");
      }
    });

    const cardEl = createEl(
      doc,
      "article",
      {
        className: "genui-approval-card",
        role: "alertdialog",
        "aria-label": gate.title || "OS-Trusted Approval Gate",
        dataset: {
          minosTrustSurface: "os-approval-gate",
          approvalId: gate.approval_id,
          bubbleId: gate.bubble_id || "",
          severity,
        },
      },
      createEl(
        doc,
        "div",
        { className: "genui-approval-top" },
        createEl(doc, "span", { className: "genui-approval-shield" }, "🛡 OS-Trusted Approval Gate"),
        createEl(
          doc,
          "span",
          { className: "genui-badge", dataset: { severity } },
          severity
        )
      ),
      createEl(
        doc,
        "h4",
        { className: "genui-approval-title" },
        gate.title || `Confirm ${gate.tool_name || "tool"}`
      ),
      createEl(
        doc,
        "p",
        { className: "genui-approval-summary" },
        gate.summary || gate.reason || "Explicit user confirmation required before execution."
      ),
      createEl(
        doc,
        "div",
        { className: "genui-approval-meta-row" },
        createEl(
          doc,
          "code",
          { className: "genui-approval-tool", dataset: { role: "tool-name" } },
          gate.tool_name || "unknown.tool"
        ),
        countdownEl
      ),
      createEl(
        doc,
        "pre",
        { className: "genui-approval-args", dataset: { role: "arguments-preview" } },
        formatArgumentsPreview(gate.arguments_preview)
      ),
      createEl(
        doc,
        "div",
        { className: "genui-approval-actions" },
        allowOnceBtn,
        allowLeaseBtn,
        denyBtn
      ),
      errorEl
    );

    return cardEl;
  });

  const stackEl = createEl(
    doc,
    "div",
    {
      className: "genui-approval-stack",
      dataset: { minosTrustZone: "host-chrome" },
    },
    cards
  );

  container.replaceChildren(stackEl);

  let intervalId = null;
  if (countdownUpdaters.length > 0) {
    intervalId = setInterval(() => {
      const now = nowFn();
      for (const fn of countdownUpdaters) {
        fn(now);
      }
    }, 1000);
    intervalId?.unref?.();
  }

  return () => {
    if (intervalId !== null) {
      clearInterval(intervalId);
      intervalId = null;
    }
  };
}
