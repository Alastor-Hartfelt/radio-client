const choice = document.getElementById("local-profile-choice");
const join = document.getElementById("local-join");
const leave = document.getElementById("local-leave");
const status = document.getElementById("local-session-status");
const canvas = document.getElementById("game");
const renderer = document.getElementById("status");
const region = document.getElementById("local-secure-region");
const touch = document.getElementById("local-secure-profile-touch");
const touchHint = document.getElementById("local-secure-profile-touch-hint");
const keyboardHint = "local-secure-profile-keys";
const directions = ["forward", "back", "left", "right"];

const OWNED_CHOICE = "owned-26-2";
const CLEAN_LEAVE = "Direct local secure profile left";

function exactPage(href) {
  const match = /^https:\/\/127\.0\.0\.1:([1-9]\d{0,4})\/local-profile-select\.html$/.exec(href);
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

function showRegion(ownedFrame) {
  const chunk = ownedFrame ? canvas.dataset.secureProfileChunk : undefined;
  const valid = typeof chunk === "string" && /^-?\d{1,7},-?\d{1,7}$/.test(chunk);
  region.hidden = !valid;
  region.textContent = valid ? "Rendered chunk: " + chunk.replace(",", ", ") : "";
}

function showTouch(ownedFrame) {
  const panel = touch.firstElementChild;
  const buttons = ownedFrame && touch.children.length === 1 && panel.id === "fixture-touch-controls" &&
    panel.dataset.mode === "secure-readonly-profile" && panel.dataset.state !== "disconnected"
      ? Array.from(panel.querySelectorAll("button")) : [];
  const available = buttons.length === directions.length && directions.every(direction =>
    buttons.some(button => button.dataset.action === direction && button.id === "fixture-touch-" + direction));
  if (touch.hidden === available) touch.hidden = !available;
  if (touchHint.hidden === available) touchHint.hidden = !available;
  const describedBy = available ? keyboardHint + " local-secure-profile-touch-hint" : keyboardHint;
  if (canvas.getAttribute("aria-describedby") !== describedBy) canvas.setAttribute("aria-describedby", describedBy);
}

function clearSignals() {
  showTouch(false);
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
  let selectedByUser = false;
  allowJoin(false);
  show("idle", "Preparing the local available profiles.");

  const refreshSelection = () => {
    const available = !!bindings && !used && selectedByUser && choice.value === OWNED_CHOICE;
    allowJoin(available);
    if (!used && bindings) show("idle", available
      ? "Ready to join the selected local profile."
      : "Choose an available local profile to enable Join.");
  };

  choice.addEventListener("change", event => {
    if (!event.isTrusted || used || !bindings || !exactPage(location.href)) return;
    selectedByUser = choice.value === OWNED_CHOICE;
    refreshSelection();
  });

  leave.addEventListener("click", event => {
    if (!event.isTrusted || !owner?.session || !owner.active || owner.leaving || !exactPage(location.href)) return;
    try {
      if (owner.session.leave(event) !== true) return;
      owner.leaving = true;
      showTouch(false);
      leave.disabled = true;
      show("leaving", "Leaving the local profile.");
    } catch {
      showTouch(false);
      leave.disabled = true;
      show("error", "The local profile could not confirm Leave.");
    }
  });

  join.addEventListener("click", async event => {
    if (!event.isTrusted || !bindings || used || join.disabled || choice.disabled
        || !selectedByUser || choice.value !== OWNED_CHOICE || !exactPage(location.href)) return;
    used = true;
    status.dataset.canJoin = "false";
    const current = {session:null, active:false, leaving:false};
    owner = current;
    clearSignals();
    show("connecting", "Joining the selected local profile.");

    const inspect = () => {
      if (owner !== current || !current.session || current.leaving) return;
      const ownedFrame = renderer.dataset.state === "ready" && renderer.dataset.renderer === "webgl2" &&
        canvas.dataset.fixtureRenderActive === "true" && Number(canvas.dataset.vertices) > 0 &&
        canvas.dataset.secureProfileReady === "true";
      showRegion(ownedFrame);
      showTouch(ownedFrame);
      if (current.active || !ownedFrame) return;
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
    observer.observe(touch, {subtree:true, childList:true, attributes:true,
      attributeFilter:["id", "data-mode", "data-action", "data-state"]});
    try {
      // Use the original trusted click while its enabled target and
      // currentTarget still belong to this document, before any await.
      const session = bindings.probe_eagler_local_profile_select(event);
      choice.disabled = true;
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
      choice.disabled = true;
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
      if (!exactPage(location.href) || typeof module.probe_eagler_local_profile_select !== "function") {
        throw new Error("Secure local profile controls unavailable.");
      }
      bindings = module;
      choice.disabled = false;
      refreshSelection();
    } catch {
      show("error", "The secure local profile controls could not start.");
    }
  }
  void prepare();
}
