const join = document.getElementById("local-join");
const status = document.getElementById("local-session-status");
const rendererStatus = document.getElementById("status");
let canvas = document.getElementById("game");
let canvasBackend;
let preferWebGl = false;

function freshCanvas() {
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
    if (restoreFocus) canvas.focus({ preventScroll: true });
  }
  canvasBackend = backend;
}

// This is not an address picker. Rust separately validates the same page
// location and chooses the one fixed same-port local WebSocket route.
function isLocalTestPage(href) {
  const match = /^http:\/\/127\.0\.0\.1:([1-9]\d{0,4})\/local-play\.html$/.exec(href);
  return match !== null && Number(match[1]) <= 65535;
}

function show(state, text) {
  status.dataset.state = state;
  status.textContent = text;
}

if (!isLocalTestPage(location.href)) {
  show("blocked", "Local Play only runs at the test harness’s 127.0.0.1 address.");
} else {
  let running = false;
  let wasm;
  join.disabled = false;
  join.addEventListener("click", async event => {
    if (!event.isTrusted || running || !isLocalTestPage(location.href)) return;
    running = true;
    join.disabled = true;
    show("connecting", "Preparing the local renderer…");
    delete status.dataset.renderer;
    delete status.dataset.rendererFallback;
    // The previous canvas is kept for review; readiness must come from a
    // new successful first frame, not the old renderer's status.
    rendererStatus.dataset.state = "awaiting-local-frame";
    let rendererFailed = false;
    let done = false;
    let dialStarted = false;
    let startupLoss = false;
    let gpu;
    let gpuAbort;
    let observer;

    const stopForGpuLoss = () => {
      preferWebGl = true;
      rendererFailed = true;
      show("error", "WebGPU stopped. Waiting for the local session to close.");
      gpuAbort?.abort();
    };

    const observeReady = () => {
      if (rendererStatus.dataset.state === "error") {
        if (gpu) stopForGpuLoss();
        else {
          rendererFailed = true;
          show("error", "The local renderer stopped. Waiting for the session to close.");
        }
        return;
      }
      if (rendererStatus.dataset.state !== "ready" ||
          rendererStatus.dataset.renderer !== status.dataset.renderer ||
          canvas.dataset.fixtureRenderActive !== "true" ||
          status.dataset.state !== "connecting") return;
      const label = status.dataset.renderer === "webgpu" ? "WebGPU" : "WebGL2";
      show("active", `Local session active · ${label}.`);
      if (document.activeElement === document.body || document.activeElement === join) {
        canvas.focus({ preventScroll: true });
      }
    };
    try {
      if (!wasm) {
        const module = await import("./pkg/radio_rust_web.js");
        await module.default();
        wasm = module;
      }
      if (!preferWebGl && navigator.gpu &&
          typeof wasm.probe_eagler_local_combined_play_webgpu === "function") {
        const candidate = freshCanvas();
        try {
          const { makeWebGpuRenderer } = await import("./webgpu.js");
          gpu = await makeWebGpuRenderer(candidate, () => new Float32Array(0), () => {
            if (done) return;
            if (!dialStarted) {
              startupLoss = true;
              return;
            }
            // The fixed probe owns this socket. Do not start a replacement
            // route here or enable retry before it has actually settled.
            stopForGpuLoss();
          });
          if (startupLoss) {
            gpu.dispose();
            gpu = undefined;
          } else {
            useCanvas(candidate, "webgpu");
          }
        } catch {
          gpu?.dispose();
          gpu = undefined;
        }
      }
      if (!isLocalTestPage(location.href)) throw new Error("Not the local test page.");
      if (!gpu) {
        // An initialized canvas cannot switch context types. A failed probe
        // on a detached candidate does not disturb an existing WebGL canvas.
        if (canvasBackend === "webgpu") useCanvas(freshCanvas(), "webgl2");
        else canvasBackend = "webgl2";
        status.dataset.rendererFallback = "true";
      }
      status.dataset.renderer = canvasBackend;
      show("connecting", "Connecting to the local test harness…");
      observer = new MutationObserver(observeReady);
      observer.observe(rendererStatus, { attributes: true, attributeFilter: ["data-state"] });
      observer.observe(canvas, { attributes: true, attributeFilter: ["data-fixture-render-active"] });

      // One trusted click, exactly one dial. The fallback path is above this
      // boundary, never in response to an active or rejected session.
      if (gpu) {
        gpuAbort = new AbortController();
        dialStarted = true;
        await wasm.probe_eagler_local_combined_play_webgpu(gpu.draw, gpu.replaceMesh, gpuAbort.signal);
      } else {
        dialStarted = true;
        await wasm.probe_eagler_local_combined_play();
      }
      if (rendererFailed) {
        show("error", "The local renderer stopped. You can try joining again.");
      } else {
        show("closed", "Local checks complete. You can join again.");
      }
    } catch {
      if (rendererFailed) {
        const retry = preferWebGl ? " You can try again with WebGL2." : " You can try joining again.";
        show("error", "The local renderer stopped." + retry);
      } else if (status.dataset.state === "active") {
        show("error", "The local session ended before the checks passed. You can try again.");
      } else {
        show("error", "Couldn’t start or keep the local session. Check the test harness and try again.");
      }
    } finally {
      done = true;
      observer?.disconnect();
      gpu?.dispose();
      running = false;
      join.disabled = false;
      join.textContent = "Join local session";
    }
  });
}
