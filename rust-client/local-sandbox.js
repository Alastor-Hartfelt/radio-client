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

function ownedRoute(href) {
  const local = /^http:\/\/127\.0\.0\.1:([1-9]\d{0,4})\/local-sandbox\.html$/.exec(href);
  if (local && Number(local[1]) <= 65535 && Number(local[1]) !== 80) {
    return { exportName: "probe_eagler_local_sandbox", readiness: "/local-sandbox-rejoin" };
  }
  const secure = /^https:\/\/127\.0\.0\.1:([1-9]\d{0,4})\/local-secure-sandbox\.html$/.exec(href);
  if (globalThis.isSecureContext === true && secure && Number(secure[1]) <= 65535 && Number(secure[1]) !== 443) {
    return { exportName: "probe_eagler_local_secure_sandbox", readiness: "/local-secure-sandbox-rejoin" };
  }
  return null;
}

const initialHref = location.href;
const route = ownedRoute(initialHref);
function exactPage() { return route !== null && location.href === initialHref; }

function show(state, text) {
  status.dataset.state = state;
  status.textContent = text;
}

const MAX_SESSIONS = 2;
const REJOIN_COOLDOWN_MS = 1000;
const REJOIN_QUERIES = 5;
const REJOIN_QUERY_MS = 300;
const REJOIN_SPACING_MS = 100;

const wait = milliseconds => new Promise(resolve => setTimeout(resolve, milliseconds));

function setJoinAvailable(available) {
  join.disabled = !available;
  status.dataset.canJoin = String(available);
}

function clearSandboxSignals() {
  renderer.dataset.state = "awaiting-local-frame";
  delete renderer.dataset.renderer;
  delete canvas.dataset.fixtureRenderActive;
  delete canvas.dataset.vertices;
  delete canvas.dataset.sandboxState;
  delete canvas.dataset.sandboxActionState;
  delete canvas.dataset.sandboxInputReady;
  delete canvas.dataset.sandboxConfirmed;
  stage.hidden = true;
  stage.textContent = "";
}

async function waitForRejoin() {
  const earliest = performance.now() + REJOIN_COOLDOWN_MS;
  await wait(REJOIN_COOLDOWN_MS);
  // The browser's local close and cooldown alone do not certify that the
  // old upstream socket retired. Only this exact, read-only adapter route
  // can release the second button; it never opens a socket.
  for (let attempt = 0; attempt < REJOIN_QUERIES; ++attempt) {
    if (!exactPage()) return false;
    const remaining = earliest - performance.now();
    if (remaining > 0) await wait(Math.ceil(remaining));
    if (performance.now() < earliest || !exactPage()) return false;
    try {
      const response = await fetch(route.readiness, {method:"GET", mode:"same-origin",
        cache:"no-store", credentials:"omit", redirect:"error",
        referrer:location.href, referrerPolicy:"same-origin",
        signal:AbortSignal.timeout(REJOIN_QUERY_MS)});
      if (response.status === 204) return exactPage();
      if (response.status !== 425) return false;
    } catch {
      return false;
    }
    if (attempt + 1 < REJOIN_QUERIES) await wait(REJOIN_SPACING_MS);
  }
  return false;
}

if (!exactPage()) {
  show("blocked", "Open the exact 127.0.0.1 page from the local test harness.");
} else {
  let owner;
  let attempts = 0;
  let bindings;
  let joinAllowed = false;
  const allowJoin = available => {
    joinAllowed = available;
    setJoinAvailable(available);
  };
  allowJoin(false);
  show("idle", "Preparing the local sandbox controls.");

  leave.addEventListener("click", event => {
    if (!event.isTrusted || !owner?.session || !owner.active || owner.leaving || !exactPage()) return;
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
    if (!event.isTrusted || !bindings || !joinAllowed || owner || attempts >= MAX_SESSIONS
        || !exactPage()) return;
    ++attempts;
    joinAllowed = false; // block DOM reentry without disabling the native Event target yet
    status.dataset.canJoin = "false";
    const current = { session:null, active:false, leaving:false };
    owner = current;
    show("connecting", attempts === 1 ? "Starting the local sandbox." : "Starting a fresh local sandbox session.");
    clearSandboxSignals();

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

    let clean = false;
    try {
      // Keep the original trusted Event currentTarget: the native binder is
      // called synchronously during dispatch, before any suspension.
      const session = bindings[route.exportName](event);
      setJoinAvailable(false);
      if (typeof session?.done?.then !== "function" || typeof session?.leave !== "function") {
        throw new Error("Local sandbox owner unavailable.");
      }
      current.session = session;
      inspect();
      const result = await session.done;
      clean = current.leaving && result === CLEAN_LEAVE;
      if (!clean) throw new Error("Local Leave not confirmed.");
    } catch {
      show("error", current.leaving
        ? "The local sandbox ended before confirming Leave."
        : "The local sandbox ended without a confirmed Leave.");
    } finally {
      observer.disconnect();
      setJoinAvailable(false);
      leave.disabled = true;
      clearSandboxSignals();
      owner = undefined;
    }
    if (!clean) return;
    if (attempts === MAX_SESSIONS) {
      show("closed", "Your browser left the second local sandbox session. The upstream close was not verified.");
      return;
    }
    show("cooldown", "Your browser left the local sandbox. Waiting for the previous connection to retire.");
    if (await waitForRejoin()) {
      join.textContent = "Join local sandbox again";
      show("closed", "Your browser left. You can join once more. The upstream close was not verified.");
      allowJoin(true);
    } else {
      show("error", "Your browser left, but the adapter did not confirm readiness for another Join.");
    }
  });

  async function prepare() {
    try {
      const module = await import("./pkg/radio_rust_web.js");
      await module.default();
      if (!exactPage() || typeof module[route.exportName] !== "function") {
        throw new Error("Local sandbox controls unavailable.");
      }
      bindings = module;
      show("idle", "Ready to start the local sandbox.");
      allowJoin(true);
    } catch {
      show("error", "The local sandbox controls could not start.");
    }
  }
  void prepare();
}
