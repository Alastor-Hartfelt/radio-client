const join = document.getElementById("local-join");
const status = document.getElementById("local-session-status");
const renderer = document.getElementById("status");
const canvas = document.getElementById("game");

// The Wasm entry point independently checks this exact page location and
// selects one fixed same-origin WebSocket path; there is no address input.
function isLocalDoorPage(href) {
  const match = /^http:\/\/127\.0\.0\.1:([1-9]\d{0,4})\/local-door\.html$/.exec(href);
  return match !== null && Number(match[1]) <= 65535;
}

function show(state, text) {
  status.dataset.state = state;
  status.textContent = text;
}

if (!isLocalDoorPage(location.href)) {
  show("blocked", "Try a Door only runs at the test harness’s 127.0.0.1 address.");
} else {
  let busy = false;
  let wasm;
  join.disabled = false;
  join.addEventListener("click", async event => {
    if (!event.isTrusted || busy || !isLocalDoorPage(location.href)) return;
    busy = true;
    join.disabled = true;
    show("connecting", "Connecting to the local door test…");
    renderer.dataset.state = "awaiting-local-frame";
    const observer = new MutationObserver(() => {
      if (renderer.dataset.state !== "ready" ||
          canvas.dataset.fixtureRenderActive !== "true" ||
          status.dataset.state !== "connecting") return;
      const touch = document.getElementById("fixture-touch-use-door") !== null;
      show("active", touch
        ? "Local world ready. Aim at the closed door and tap Use door once."
        : "Local world ready. Aim at the closed door and right-click once.");
      if (document.activeElement === document.body || document.activeElement === join) {
        canvas.focus({ preventScroll: true });
      }
    });
    observer.observe(renderer, { attributes: true, attributeFilter: ["data-state"] });
    observer.observe(canvas, {
      attributes: true,
      attributeFilter: ["data-fixture-render-active"],
    });

    try {
      if (!wasm) {
        const module = await import("./pkg/radio_rust_web.js");
        await module.default();
        wasm = module;
      }
      if (!isLocalDoorPage(location.href)) throw new Error("Not the local door test page.");
      await wasm.probe_eagler_local_door();
      show("closed", "Door, chat, and inventory checks complete. You can join again.");
    } catch {
      if (status.dataset.state === "active") {
        show("error", "The local session ended before door checks passed. You can try again.");
      } else {
        show("error", "Couldn’t start the local door test. Check the harness and try again.");
      }
    } finally {
      observer.disconnect();
      busy = false;
      join.disabled = false;
    }
  });
}
