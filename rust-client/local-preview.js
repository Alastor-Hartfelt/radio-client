const join = document.getElementById("local-preview-join");
const leave = document.getElementById("local-preview-leave");
const touchPanel = document.getElementById("local-preview-touch");
const notices = document.getElementById("local-preview-notices");
const players = document.getElementById("local-preview-players");
const inventory = document.getElementById("local-preview-inventory");
const inventoryStatus = document.getElementById("local-preview-inventory-status");
const controlHint = document.getElementById("local-preview-controls");
const keyboardHint = controlHint?.innerHTML;
const status = document.getElementById("local-preview-status");
const renderer = document.getElementById("status");
let canvas = document.getElementById("game");
let canvasBackend;
let preferWebGl = false;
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

function freshCanvas() {
  // A canvas can only have one context type. Probe on a fresh detached
  // clone and never hand a failed WebGPU canvas to the WebGL2 renderer.
  const replacement = canvas.cloneNode(true);
  for (const name of replacement.getAttributeNames()) {
    if (name.startsWith("data-")) replacement.removeAttribute(name);
  }
  return replacement;
}

function useCanvas(replacement, backend) {
  if (replacement !== canvas) {
    const restoreFocus = document.activeElement === canvas;
    canvas.replaceWith(replacement);
    canvas = replacement;
    if (restoreFocus) canvas.focus({preventScroll: true});
  }
  canvasBackend = backend;
}

function disposeGpu(gpu) {
  try { gpu?.dispose(); } catch { /* Renderer cleanup must not unlock or redial a live session. */ }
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
  if (players) players.hidden = true;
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
  current.ended = true;
  disposeGpu(current.gpu);
  current.gpu = undefined;
  attempt = undefined;
  retryAt = performance.now() + REJOIN_DELAY_MS;
  refreshControls();
  show(state, message + " You can rejoin in 5 seconds.");
  releaseAfterCooldown();
}

function stopForWebGpuLoss(current) {
  if (attempt !== current || current.ended || current.leaveRequested) return;
  if (!current.dialStarted) {
    current.startupGpuLost = true;
    return;
  }
  preferWebGl = true;
  current.rendererFailed = true;
  current.leaveRequested = true;
  current.noticeObserver?.disconnect();
  hidePreviewExtras();
  show("error", "WebGPU stopped. Waiting for the local session to close…");
  refreshControls();
  // Native settlement retires input/render owners; this is not a normal Leave.
  current.gpuAbort.abort();
}

function ownedGpuHook(current, gpu, name) {
  return (...args) => {
    try {
      return gpu[name](...args);
    } catch (error) {
      // Rust may be borrowing the live probe while calling this hook.
      // Its abort listener queues settlement; do not call native Leave here.
      try {
        if (current.gpu === gpu) stopForWebGpuLoss(current);
      } finally {
        throw error;
      }
    }
  };
}

function inspectFrame(current) {
  if (attempt !== current || current.leaveRequested || !current.session) return;
  if (renderer.dataset.state === "error") {
    if (current.gpu) {
      stopForWebGpuLoss(current);
      return;
    }
    current.rendererFailed = true;
    show("error", "The renderer stopped. Closing the local session…");
    requestLeave(current, false);
    return;
  }
  if (status.dataset.state !== "connecting" || renderer.dataset.state !== "ready" ||
      renderer.dataset.renderer !== current.backend || canvas.dataset.fixtureRenderActive !== "true" ||
      !(Number(canvas.dataset.vertices) > 0)) return;
  current.active = true;
  const backendLabel = current.backend === "webgpu" ? "WebGPU" : "WebGL2";
  show("active", `Local preview active · ${backendLabel}.`);
  refreshNotices(current);
  if (inventory) inventory.hidden = false;
  if (touchPanel?.querySelector('[data-mode="readonly-preview"]')) {
    touchPanel.hidden = false;
    if (controlHint) controlHint.textContent = "Drag on the game to look around, hold a direction on the touch pad to move, or tap Jump. This preview is read-only.";
  } else if (controlHint) {
    controlHint.append(" Hold the left mouse button and drag inside the game to look around.");
    if (globalThis.navigator?.maxTouchPoints === 0 &&
        globalThis.matchMedia?.("(hover: hover) and (pointer: fine)")?.matches === true &&
        globalThis.matchMedia?.("(any-pointer: coarse)")?.matches === false) {
      controlHint.append(" Press Space to jump.");
    }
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
  // During Wasm and renderer preparation there is no socket. start()
  // observes leaveRequested before the binding; after that, native owns teardown.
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

async function prepareWebGpu(current) {
  if (preferWebGl || !globalThis.navigator?.gpu ||
      typeof wasm.probe_eagler_local_preview_webgpu !== "function") return;
  let gpu;
  try {
    const candidate = freshCanvas();
    const { makeWebGpuRenderer } = await import("./webgpu.js");
    if (attempt !== current || current.leaveRequested || !isLocalPreview()) return;
    gpu = await makeWebGpuRenderer(candidate, () => new Float32Array(0), () => stopForWebGpuLoss(current));
    if (attempt !== current || current.leaveRequested || !isLocalPreview()) return;
    if (current.startupGpuLost) {
      preferWebGl = true;
      return;
    }
    useCanvas(candidate, "webgpu");
    current.gpu = gpu;
    gpu = undefined;
  } catch {
    // Don't keep reopening a rejected provider on each Join. This page will
    // use WebGL2 until reloaded; a user-canceled probe is not a failure.
    if (attempt === current && !current.leaveRequested && isLocalPreview()) preferWebGl = true;
  } finally {
    disposeGpu(gpu);
  }
}

function rendererFailureMessage(current) {
  return current.backend === "webgpu"
    ? "WebGPU stopped. The next Join will use WebGL2."
    : "The WebGL2 renderer stopped.";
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
    await prepareWebGpu(current);
    if (attempt !== current) return;
    if (current.leaveRequested) {
      finish(current, "closed", "Join canceled before connecting.");
      return;
    }
    if (!isLocalPreview()) throw new Error("Not the local preview page.");
    // A loss callback can land after the helper returned but before this
    // continuation runs. The unused GPU canvas is still replaceable here.
    if (current.gpu && current.startupGpuLost) {
      preferWebGl = true;
      disposeGpu(current.gpu);
      current.gpu = undefined;
    }
    if (!current.gpu) {
      if (canvasBackend === "webgpu") useCanvas(freshCanvas(), "webgl2");
      else canvasBackend = "webgl2";
    }
    current.backend = canvasBackend;
    show("connecting", "Connecting to the local test harness…");
    current.observer = new MutationObserver(() => inspectFrame(current));
    if (notices) {
      current.noticeObserver = new MutationObserver(() => refreshNotices(current));
      current.noticeObserver.observe(notices, {childList:true, subtree:true, attributes:true, attributeFilter:["hidden"]});
    }
    current.observer.observe(renderer, {attributes: true, attributeFilter: ["data-state", "data-renderer"]});
    current.observer.observe(canvas, {attributes: true, attributeFilter: ["data-vertices", "data-fixture-render-active"]});
    // Exactly one binding may be invoked per trusted Join. Any native
    // rejection or renderer failure from this point is terminal, not fallback.
    if (current.gpu) {
      current.gpuAbort = new AbortController();
      current.dialStarted = true;
      current.session = wasm.probe_eagler_local_preview_webgpu(
        ownedGpuHook(current, current.gpu, "draw"),
        ownedGpuHook(current, current.gpu, "replaceMesh"),
        current.gpuAbort.signal);
    } else {
      current.dialStarted = true;
      current.session = wasm.probe_eagler_local_preview();
    }
    inspectFrame(current);
    const result = await current.session.done;
    if (current.rendererFailed) {
      finish(current, "error", rendererFailureMessage(current));
    } else if (current.userLeave && !current.leaveFailed && result === CLEAN_LEAVE) {
      finish(current, "closed", current.active ? "You left the local preview." : "Join canceled.");
    } else {
      finish(current, "error", "The local session disconnected unexpectedly.");
    }
  } catch {
    if (current.rendererFailed) {
      finish(current, "error", rendererFailureMessage(current));
    } else if (current.userLeave) {
      finish(current, "error", current.active
        ? "The local session disconnected before confirming Leave."
        : "Join stopped before the local connection could close cleanly.");
    } else {
      finish(current, "error", current.active
        ? "The local session disconnected unexpectedly."
        : "Couldn’t join. Check that the local test harness is running and WebGPU or WebGL2 is available.");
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
