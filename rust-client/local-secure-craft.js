const join = document.getElementById("local-join");
const status = document.getElementById("local-session-status");
const renderer = document.getElementById("status");
const canvas = document.getElementById("game");

function exactPage(href) {
  const match = /^https:\/\/127\.0\.0\.1:([1-9]\d{0,4})\/local-secure-craft\.html$/.exec(href);
  const port = Number(match?.[1]);
  return match !== null && port <= 65535 && port !== 443 && globalThis.isSecureContext === true;
}

function show(state, message) {
  status.dataset.state = state;
  status.textContent = message;
}

if (!exactPage(location.href)) {
  show("blocked", "Open the secure numeric loopback page provided by the Radio test harness.");
} else {
  let binding, used = false;
  join.addEventListener("click", async event => {
    if (!event.isTrusted || used || join.disabled || !binding || !exactPage(location.href)) return;
    used = true;
    show("connecting", "Joining the owned crafting world.");
    const inspect = () => {
      if (status.dataset.state !== "connecting" || renderer.dataset.state !== "ready" ||
          renderer.dataset.renderer !== "webgl2" || canvas.dataset.fixtureRenderActive !== "true" ||
          !(Number(canvas.dataset.vertices) > 0)) return;
      show("active", "Local world rendered. Aim at the table and right-click.");
      if (document.activeElement === join || document.activeElement === document.body) {
        canvas.focus({preventScroll:true});
      }
    };
    const observer = new MutationObserver(inspect);
    observer.observe(renderer, {attributes:true,attributeFilter:["data-state","data-renderer"]});
    observer.observe(canvas, {attributes:true,attributeFilter:["data-fixture-render-active","data-vertices"]});
    try {
      // The Rust gate receives the actual enabled Join event before any await.
      const session = binding(event);
      join.disabled = true;
      inspect();
      await session;
      show("closed", "The local crafting session ended. Reopen the test page to try again.");
    } catch {
      show("error", "The local crafting session ended. No successful recipe is assumed.");
    } finally {
      join.disabled = true;
      observer.disconnect();
    }
  });
  async function prepare() {
    try {
      const wasm = await import("./pkg/radio_rust_web.js");
      await wasm.default();
      if (!exactPage(location.href) || typeof wasm.probe_eagler_local_secure_craft !== "function") {
        throw new Error("Secure craft controls unavailable.");
      }
      binding = wasm.probe_eagler_local_secure_craft;
      show("idle", "Ready to join the owned crafting world.");
      join.disabled = false;
    } catch {
      show("error", "The secure crafting controls could not start.");
    }
  }
  void prepare();
}
