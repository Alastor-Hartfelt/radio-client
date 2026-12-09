const join = document.getElementById("local-join");
const status = document.getElementById("local-session-status");
const rendererStatus = document.getElementById("status");
const canvas = document.getElementById("game");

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
    show("connecting", "Connecting to the local test harness…");
    // The previous canvas is kept for review; readiness must come from a
    // new successful first frame, not the old renderer's status.
    rendererStatus.dataset.state = "awaiting-local-frame";
    let rendererFailed = false;

    const observeReady = () => {
      if (rendererStatus.dataset.state === "error") {
        rendererFailed = true;
        show("error", "The local renderer stopped. Waiting for the session to close.");
        return;
      }
      if (rendererStatus.dataset.state !== "ready" ||
          canvas.dataset.fixtureRenderActive !== "true" ||
          status.dataset.state !== "connecting") return;
      show("active", "Local session active.");
      if (document.activeElement === document.body || document.activeElement === join) {
        canvas.focus({ preventScroll: true });
      }
    };
    const observer = new MutationObserver(observeReady);
    observer.observe(rendererStatus, { attributes: true, attributeFilter: ["data-state"] });
    observer.observe(canvas, { attributes: true, attributeFilter: ["data-fixture-render-active"] });

    try {
      if (!wasm) {
        const module = await import("./pkg/radio_rust_web.js");
        await module.default();
        wasm = module;
      }
      await wasm.probe_eagler_local_combined_play();
      if (rendererFailed) {
        show("error", "The local renderer stopped. You can try joining again.");
      } else {
        show("closed", "Local checks complete. You can join again.");
      }
    } catch {
      if (status.dataset.state === "active") {
        show("error", "The local session ended before the checks passed. You can try again.");
      } else {
        show("error", "Couldn’t start or keep the local session. Check the test harness and try again.");
      }
    } finally {
      observer.disconnect();
      running = false;
      join.disabled = false;
      join.textContent = "Join local session";
    }
  });
}
