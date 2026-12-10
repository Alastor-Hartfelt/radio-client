const join = document.getElementById("local-join");
const leave = document.getElementById("local-leave");
const status = document.getElementById("local-session-status");
const stage = document.getElementById("local-survival-sandbox-stage");
const canvas = document.getElementById("game");
const renderer = document.getElementById("status");

const CLEAN_LEAVE = "Direct local Survival sandbox left";
const instructions = new Map([
  ["waiting", "Waiting for the local world and a verified empty hand."],
  ["ready", "Aim at an allowed dirt block and hold the left mouse button still."],
  ["holding", "Keep holding to finish the attempt. Release to stop it early."],
  ["pending", "Waiting for the server to confirm the break."],
  ["retired", "The sandbox is no longer accepting mining input."],
]);

function ownedExport(href) {
  const local = /^http:\/\/127\.0\.0\.1:([1-9]\d{0,4})\/local-survival-sandbox\.html$/.exec(href);
  if (local && Number(local[1]) <= 65535 && Number(local[1]) !== 80) {
    return "probe_eagler_local_survival_sandbox";
  }
  const secure = /^https:\/\/127\.0\.0\.1:([1-9]\d{0,4})\/local-secure-survival\.html$/.exec(href);
  if (globalThis.isSecureContext === true && secure && Number(secure[1]) <= 65535 && Number(secure[1]) !== 443) {
    return "probe_eagler_local_secure_survival";
  }
  return null;
}

const initialHref = location.href;
const exportName = ownedExport(initialHref);
function exactPage() { return exportName !== null && location.href === initialHref; }

function show(state, text) {
  status.dataset.state = state;
  status.textContent = text;
}

function allowJoin(available) {
  join.disabled = !available;
  status.dataset.canJoin = String(available);
}

function clearSignals() {
  renderer.dataset.state = "awaiting-local-frame";
  delete renderer.dataset.renderer;
  delete canvas.dataset.fixtureRenderActive;
  delete canvas.dataset.vertices;
  delete canvas.dataset.survivalSandboxState;
  delete canvas.dataset.survivalSandboxInputReady;
  delete canvas.dataset.survivalSandboxConfirmed;
  stage.hidden = true;
  stage.textContent = "";
}

if (!exactPage()) {
  show("blocked", "Open the exact 127.0.0.1 page from the local test harness.");
} else {
  let owner;
  let used = false;
  let bindings;
  allowJoin(false);
  show("idle", "Preparing the local Survival sandbox controls.");

  leave.addEventListener("click", event => {
    if (!event.isTrusted || !owner?.session || !owner.active || owner.leaving || !exactPage()) return;
    try {
      if (owner.session.leave(event) !== true) return;
      owner.leaving = true;
      leave.disabled = true;
      stage.hidden = true;
      show("leaving", "Leaving the local Survival sandbox.");
    } catch {
      leave.disabled = true;
      show("error", "The local Survival sandbox could not confirm Leave.");
    }
  });

  join.addEventListener("click", async event => {
    if (!event.isTrusted || !bindings || used || !exactPage()) return;
    used = true;
    // Native checks the original enabled button while this Event is firing.
    status.dataset.canJoin = "false";
    const current = {session:null, active:false, leaving:false};
    owner = current;
    show("connecting", "Starting the local Survival sandbox.");
    clearSignals();

    const inspect = () => {
      if (owner !== current || !current.session || current.leaving) return;
      const state = canvas.dataset.survivalSandboxState;
      const ownedFrame = renderer.dataset.state === "ready" && renderer.dataset.renderer === "webgl2" &&
        canvas.dataset.fixtureRenderActive === "true" && Number(canvas.dataset.vertices) > 0;
      if (!ownedFrame || !instructions.has(state)) {
        stage.hidden = true;
        return;
      }
      if (!current.active) {
        current.active = true;
        leave.disabled = false;
        show("active", "The local Survival sandbox is open.");
        if (document.activeElement === join || document.activeElement === document.body) {
          canvas.focus({preventScroll:true});
        }
      }
      const count = canvas.dataset.survivalSandboxConfirmed;
      const prefix = instructions.get(state);
      const text = /^(?:0|1|2)$/.test(count ?? "") ? `${prefix} Confirmed breaks: ${count}.` : prefix;
      if (stage.textContent !== text) stage.textContent = text;
      if (stage.hidden) stage.hidden = false;
    };

    const observer = new MutationObserver(inspect);
    observer.observe(canvas, {attributes:true, attributeFilter:[
      "data-survival-sandbox-state", "data-survival-sandbox-confirmed", "data-fixture-render-active", "data-vertices",
    ]});
    observer.observe(renderer, {attributes:true, attributeFilter:["data-state", "data-renderer"]});

    try {
      // Invoke native synchronously on the original trusted click, before
      // disabling its target or awaiting the session result.
      const session = bindings[exportName](event);
      allowJoin(false);
      if (typeof session?.done?.then !== "function" || typeof session?.leave !== "function") {
        throw new Error("Local Survival sandbox owner unavailable.");
      }
      current.session = session;
      inspect();
      const result = await session.done;
      if (!current.leaving || result !== CLEAN_LEAVE) throw new Error("Local Leave not confirmed.");
      show("closed", "Your browser left the local Survival sandbox. The upstream close was not verified.");
    } catch {
      show("error", current.leaving
        ? "The local Survival sandbox ended before confirming Leave."
        : "The local Survival sandbox ended without a confirmed Leave.");
    } finally {
      observer.disconnect();
      allowJoin(false);
      leave.disabled = true;
      clearSignals();
      owner = undefined;
    }
  });

  async function prepare() {
    try {
      const module = await import("./pkg/radio_rust_web.js");
      await module.default();
      if (!exactPage() || typeof module[exportName] !== "function") {
        throw new Error("Local Survival sandbox controls unavailable.");
      }
      bindings = module;
      show("idle", "Ready to start the local Survival sandbox.");
      allowJoin(true);
    } catch {
      show("error", "The local Survival sandbox controls could not start.");
    }
  }
  void prepare();
}
