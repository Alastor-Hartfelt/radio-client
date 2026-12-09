const join = document.getElementById("local-preview-join");
const leave = document.getElementById("local-preview-leave");
const touchPanel = document.getElementById("local-preview-touch");
const notices = document.getElementById("local-preview-notices");
const inventory = document.getElementById("local-preview-inventory");
const inventoryStatus = document.getElementById("local-preview-inventory-status");
const controlHint = document.getElementById("local-preview-controls");
const keyboardHint = controlHint?.innerHTML;
const status = document.getElementById("local-preview-status");
const renderer = document.getElementById("status");
const canvas = document.getElementById("game");
const REJOIN_DELAY_MS = 5_000;
const CLEAN_LEAVE = "Direct local preview left";
let wasm;
let attempt;
let retryAt = 0;
let retryTimer;

function isLocalPreview() {
  const match = /^http:\/\/127\.0\.0\.1:([1-9]\d{0,4})\/local-preview\.html$/.exec(location.href);
  return match !== null && Number(match[1]) <= 65535;
}

function show(state, message) {
  status.dataset.state = state;
  status.textContent = message;
}

function refreshControls() {
  const canJoin = !attempt && isLocalPreview() && performance.now() >= retryAt;
  join.disabled = !canJoin;
  leave.disabled = !attempt || attempt.leaveRequested;
  status.dataset.canJoin = String(canJoin);
}

function releaseAfterCooldown() {
  clearTimeout(retryTimer);
  const remaining = retryAt - performance.now();
  if (remaining > 0) {
    retryTimer = setTimeout(releaseAfterCooldown, remaining);
    return;
  }
  refreshControls();
  if (status.dataset.canJoin === "true") {
    status.textContent = status.textContent.replace(" You can rejoin in 5 seconds.", " You can join again.");
  }
}

function refreshNotices(current) {
  if (!notices || attempt !== current) return;
  const showNotices = current.active === true && !current.leaveRequested &&
    notices.querySelector("#fixture-system-chat:not([hidden]), #fixture-action-bar:not([hidden])") !== null;
  if (notices.hidden !== !showNotices) notices.hidden = !showNotices;
}

function hidePreviewExtras() {
  if (notices) notices.hidden = true;
  if (inventory) {
    inventory.open = false;
    inventory.hidden = true;
  }
  if (inventoryStatus) inventoryStatus.hidden = false;
  if (touchPanel) touchPanel.hidden = true;
  if (controlHint && keyboardHint !== undefined) controlHint.innerHTML = keyboardHint;
}

function finish(current, state, message) {
  if (attempt !== current) return;
  current.observer?.disconnect();
  current.noticeObserver?.disconnect();
  hidePreviewExtras();
  attempt = undefined;
  retryAt = performance.now() + REJOIN_DELAY_MS;
  refreshControls();
  show(state, message + " You can rejoin in 5 seconds.");
  releaseAfterCooldown();
}

function inspectFrame(current) {
  if (attempt !== current || current.leaveRequested || !current.session) return;
  if (renderer.dataset.state === "error") {
    current.rendererFailed = true;
    show("error", "The renderer stopped. Closing the local session…");
    requestLeave(current, false);
    return;
  }
  if (status.dataset.state !== "connecting" || renderer.dataset.state !== "ready" ||
      renderer.dataset.renderer !== "webgl2" || canvas.dataset.fixtureRenderActive !== "true" ||
      !(Number(canvas.dataset.vertices) > 0)) return;
  current.active = true;
  show("active", "Local preview active · WebGL2.");
  refreshNotices(current);
  if (inventory) inventory.hidden = false;
  if (touchPanel?.querySelector('[data-mode="readonly-preview"]')) {
    touchPanel.hidden = false;
    if (controlHint) controlHint.textContent = "Drag on the game to look around, and hold a direction on the touch pad to move. This preview is read-only.";
  } else if (controlHint) {
    controlHint.append(" Hold the left mouse button and drag inside the game to look around.");
  }
  if (document.activeElement === document.body || document.activeElement === join) {
    canvas.focus({preventScroll: true});
  }
}

function requestLeave(current, byUser) {
  if (attempt !== current || current.leaveRequested) return;
  current.leaveRequested = true;
  current.userLeave = byUser;
  current.noticeObserver?.disconnect();
  hidePreviewExtras();
  if (byUser) show("leaving", current.active ? "Leaving the local preview…" : "Canceling Join…");
  refreshControls();
  // During Wasm preparation there is no socket. start() observes leaveRequested
  // before calling the binding. After that point, native owns socket teardown.
  if (!current.session) return;
  try {
    current.session.leave();
  } catch {
    // Do not unlock a potentially live session on an exception from leave().
    // Its bounded native done promise remains the authority to allow a retry.
    current.leaveFailed = true;
    show("error", "Couldn’t request a clean leave. Waiting for the local session to close…");
  }
}

async function start(current) {
  try {
    if (!wasm) {
      const module = await import("./pkg/radio_rust_web.js");
      await module.default();
      wasm = module;
    }
    if (current.leaveRequested) {
      finish(current, "closed", "Join canceled before connecting.");
      return;
    }
    if (!isLocalPreview()) throw new Error("Not the local preview page.");
    show("connecting", "Connecting to the local test harness…");
    current.observer = new MutationObserver(() => inspectFrame(current));
    if (notices) {
      current.noticeObserver = new MutationObserver(() => refreshNotices(current));
      current.noticeObserver.observe(notices, {childList:true, subtree:true, attributes:true, attributeFilter:["hidden"]});
    }
    current.observer.observe(renderer, {attributes: true, attributeFilter: ["data-state", "data-renderer"]});
    current.observer.observe(canvas, {attributes: true, attributeFilter: ["data-vertices", "data-fixture-render-active"]});
    current.session = wasm.probe_eagler_local_preview();
    inspectFrame(current);
    const result = await current.session.done;
    if (current.rendererFailed) {
      finish(current, "error", "The WebGL2 renderer stopped.");
    } else if (current.userLeave && !current.leaveFailed && result === CLEAN_LEAVE) {
      finish(current, "closed", current.active ? "You left the local preview." : "Join canceled.");
    } else {
      finish(current, "error", "The local session disconnected unexpectedly.");
    }
  } catch {
    if (current.rendererFailed) {
      finish(current, "error", "The WebGL2 renderer stopped.");
    } else if (current.userLeave) {
      finish(current, "error", current.active
        ? "The local session disconnected before confirming Leave."
        : "Join stopped before the local connection could close cleanly.");
    } else {
      finish(current, "error", current.active
        ? "The local session disconnected unexpectedly."
        : "Couldn’t join. Check that the local test harness is running and WebGL2 is available.");
    }
  }
}

if (!isLocalPreview()) {
  show("blocked", "Open this page through the Radio test harness at its 127.0.0.1 address.");
} else {
  show("idle", "Ready to join the local test harness.");
  join.addEventListener("click", event => {
    if (!event.isTrusted || attempt || !isLocalPreview() || performance.now() < retryAt) return;
    const current = {};
    attempt = current;
    // A previous attempt's last frame can remain on the canvas for inspection,
    // but its diagnostics cannot certify a fresh connection.
    renderer.dataset.state = "awaiting-local-frame";
    delete renderer.dataset.renderer;
    delete canvas.dataset.vertices;
    delete canvas.dataset.fixtureRenderActive;
    show("connecting", "Preparing the local preview…");
    refreshControls();
    void start(current);
  });
  leave.addEventListener("click", event => {
    if (event.isTrusted && attempt) requestLeave(attempt, true);
  });
}
refreshControls();
