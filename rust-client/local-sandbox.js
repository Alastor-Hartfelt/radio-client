const join = document.getElementById("local-join");
const leave = document.getElementById("local-leave");
const status = document.getElementById("local-session-status");
const stage = document.getElementById("local-sandbox-stage");
const canvas = document.getElementById("game");
const renderer = document.getElementById("status");

const CLEAN_LEAVE = "Direct local sandbox left";
const instructions = new Map([
  ["waiting", "Waiting for the local world."],
  ["ready", "The sandbox is ready for input."],
  ["pending", "Waiting for the server to respond to the edit."],
  ["retired", "The sandbox is no longer accepting edits."],
]);

function exactPage(href) {
  const match = /^http:\/\/127\.0\.0\.1:([1-9]\d{0,4})\/local-sandbox\.html$/.exec(href);
  return match !== null && Number(match[1]) <= 65535;
}

function show(state, text) {
  status.dataset.state = state;
  status.textContent = text;
}

if (!exactPage(location.href)) {
  show("blocked", "Open the exact 127.0.0.1 page from the local test harness.");
} else {
  let owner;
  let used = false;
  join.disabled = false;
  show("idle", "Ready to start the local sandbox.");

  leave.addEventListener("click", event => {
    if (!event.isTrusted || !owner?.session || !owner.active || owner.leaving || !exactPage(location.href)) return;
    try {
      if (owner.session.leave(event) !== true) return;
      owner.leaving = true;
      leave.disabled = true;
      stage.hidden = true;
      show("leaving", "Leaving the local sandbox.");
    } catch {
      leave.disabled = true;
      show("error", "The local sandbox could not confirm Leave.");
    }
  });

  join.addEventListener("click", async event => {
    if (!event.isTrusted || used || !exactPage(location.href)) return;
    used = true;
    join.disabled = true;
    const current = { session:null, active:false, leaving:false };
    owner = current;
    show("connecting", "Starting the local sandbox.");
    renderer.dataset.state = "awaiting-local-frame";
    delete renderer.dataset.renderer;
    delete canvas.dataset.fixtureRenderActive;
    delete canvas.dataset.vertices;
    delete canvas.dataset.sandboxState;
    delete canvas.dataset.sandboxConfirmed;

    const inspect = () => {
      if (owner !== current || !current.session || current.leaving) return;
      const state = canvas.dataset.sandboxState;
      const ownedFrame = renderer.dataset.state === "ready" && renderer.dataset.renderer === "webgl2" &&
        canvas.dataset.fixtureRenderActive === "true" && Number(canvas.dataset.vertices) > 0;
      if (!ownedFrame || !instructions.has(state)) {
        if (!stage.hidden) stage.hidden = true;
        return;
      }
      if (!current.active) {
        current.active = true;
        leave.disabled = false;
        show("active", "Local sandbox is open.");
        if (document.activeElement === join || document.activeElement === document.body) {
          canvas.focus({preventScroll:true});
        }
      }
      const count = canvas.dataset.sandboxConfirmed;
      const prefix = instructions.get(state);
      const text = /^(?:0|[1-9]\d{0,3})$/.test(count ?? "") ? `${prefix} Confirmed edits: ${count}.` : prefix;
      if (stage.textContent !== text) stage.textContent = text;
      stage.hidden = false;
    };

    const observer = new MutationObserver(inspect);
    observer.observe(canvas, {attributes:true, attributeFilter:[
      "data-sandbox-state", "data-sandbox-confirmed", "data-fixture-render-active", "data-vertices",
    ]});
    observer.observe(renderer, {attributes:true, attributeFilter:["data-state", "data-renderer"]});

    try {
      const bindings = await import("./pkg/radio_rust_web.js");
      await bindings.default();
      if (owner !== current || !exactPage(location.href)) throw new Error("Local sandbox page changed.");
      const session = bindings.probe_eagler_local_sandbox();
      if (typeof session?.done?.then !== "function" || typeof session?.leave !== "function") {
        throw new Error("Local sandbox owner unavailable.");
      }
      current.session = session;
      inspect();
      const result = await session.done;
      if (!current.leaving || result !== CLEAN_LEAVE) throw new Error("Local Leave not confirmed.");
      show("closed", "Your browser left the local sandbox. The upstream close was not verified.");
    } catch {
      show("error", current.leaving
        ? "The local sandbox ended before confirming Leave."
        : "The local sandbox ended without a confirmed Leave.");
    } finally {
      observer.disconnect();
      leave.disabled = true;
      stage.hidden = true;
      stage.textContent = "";
      owner = undefined;
    }
  });
}
