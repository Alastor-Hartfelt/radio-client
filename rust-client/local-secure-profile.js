const join = document.getElementById("local-join");
const leave = document.getElementById("local-leave");
const status = document.getElementById("local-session-status");
const canvas = document.getElementById("game");
const renderer = document.getElementById("status");
const region = document.getElementById("local-secure-region");

const CLEAN_LEAVE = "Direct local secure profile left";

function exactPage(href) {
  const match = /^https:\/\/127\.0\.0\.1:([1-9]\d{0,4})\/local-secure-profile\.html$/.exec(href);
  return match !== null && Number(match[1]) <= 65535 && Number(match[1]) !== 443 && globalThis.isSecureContext === true;
}

function show(state, text) {
  status.dataset.state = state;
  status.textContent = text;
}

function allowJoin(available) {
  join.disabled = !available;
  status.dataset.canJoin = String(available);
}

function showRegion() {
  const chunk = canvas.dataset.secureProfileReady === "true" ? canvas.dataset.secureProfileChunk : undefined;
  const valid = typeof chunk === "string" && /^-?\d{1,7},-?\d{1,7}$/.test(chunk);
  region.hidden = !valid;
  region.textContent = valid ? "Rendered chunk: " + chunk.replace(",", ", ") : "";
}

function clearSignals() {
  region.hidden = true;
  region.textContent = "";
  renderer.dataset.state = "awaiting-local-frame";
  delete renderer.dataset.renderer;
  delete canvas.dataset.fixtureRenderActive;
  delete canvas.dataset.vertices;
}

if (!exactPage(location.href)) {
  show("blocked", "Open the secure numeric loopback page provided by the Radio test harness.");
} else {
  let bindings;
  let owner;
  let used = false;
  allowJoin(false);
  show("idle", "Preparing the local profile controls.");

  leave.addEventListener("click", event => {
    if (!event.isTrusted || !owner?.session || !owner.active || owner.leaving || !exactPage(location.href)) return;
    try {
      if (owner.session.leave(event) !== true) return;
      owner.leaving = true;
      leave.disabled = true;
      show("leaving", "Leaving the local profile.");
    } catch {
      leave.disabled = true;
      show("error", "The local profile could not confirm Leave.");
    }
  });

  join.addEventListener("click", async event => {
    if (!event.isTrusted || !bindings || used || !exactPage(location.href)) return;
    used = true;
    status.dataset.canJoin = "false";
    const current = {session:null, active:false, leaving:false};
    owner = current;
    clearSignals();
    show("connecting", "Joining the owned local profile.");

    const inspect = () => {
      if (owner !== current || !current.session || current.leaving) return;
      showRegion();
      if (current.active) return;
      const ownedFrame = renderer.dataset.state === "ready" && renderer.dataset.renderer === "webgl2" &&
        canvas.dataset.fixtureRenderActive === "true" && Number(canvas.dataset.vertices) > 0 &&
        canvas.dataset.secureProfileReady === "true";
      if (!ownedFrame) return;
      current.active = true;
      leave.disabled = false;
      show("active", "The read-only local world is open.");
      if (document.activeElement === join || document.activeElement === document.body) {
        canvas.focus({preventScroll:true});
      }
    };

    const observer = new MutationObserver(inspect);
    observer.observe(canvas, {attributes:true, attributeFilter:["data-fixture-render-active", "data-vertices", "data-secure-profile-ready", "data-secure-profile-chunk"]});
    observer.observe(renderer, {attributes:true, attributeFilter:["data-state", "data-renderer"]});
    try {
      // Use the original trusted click while its enabled target and
      // currentTarget still belong to this document, before any await.
      const session = bindings.probe_eagler_local_secure_profile(event);
      allowJoin(false);
      if (typeof session?.done?.then !== "function" || typeof session?.leave !== "function") {
        throw new Error("Secure local profile owner unavailable.");
      }
      current.session = session;
      inspect();
      const result = await session.done;
      if (!current.leaving || result !== CLEAN_LEAVE) throw new Error("Local Leave not confirmed.");
      show("closed", "Your browser left the local profile. The upstream close was not verified.");
    } catch {
      show("error", current.leaving
        ? "The local profile ended before confirming Leave."
        : "The local profile ended without a confirmed Leave.");
    } finally {
      observer.disconnect();
      leave.disabled = true;
      allowJoin(false);
      clearSignals();
      delete canvas.dataset.secureProfileReady;
      delete canvas.dataset.secureProfileChunk;
      owner = undefined;
    }
  });

  async function prepare() {
    try {
      // Only same-origin Wasm assets warm here; the native binder opens a
      // socket solely on an explicit trusted Join.
      const module = await import("./pkg/radio_rust_web.js");
      await module.default();
      if (!exactPage(location.href) || typeof module.probe_eagler_local_secure_profile !== "function") {
        throw new Error("Secure local profile controls unavailable.");
      }
      bindings = module;
      show("idle", "Ready to join the owned local profile.");
      allowJoin(true);
    } catch {
      show("error", "The secure local profile controls could not start.");
    }
  }
  void prepare();
}
