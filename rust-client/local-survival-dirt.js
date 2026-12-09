const join = document.getElementById("local-join");
const leave = document.getElementById("local-leave");
const status = document.getElementById("local-session-status");
const guidance = document.getElementById("local-dirt-stage");
const canvas = document.getElementById("game");
const renderer = document.getElementById("status");

const steps = new Map([
  ["waiting", "Waiting for the local world and verified empty hand."],
  ["ready", "Hold the left mouse button without moving. Keep holding until the server confirms the break."],
  ["holding", "Keep holding. Lifting the button early ends this attempt."],
  ["awaiting-authority", "Waiting for the server to confirm the break and the opening to render."],
  ["passage", "Release the mouse button. Press and hold W to walk through the opening."],
  ["gameplay-verified", "Break and passage verified. Remaining in the local world for observation; no more gameplay inputs are sent."],
]);

function exactPage(href) {
  const parsed = /^http:\/\/127\.0\.0\.1:([1-9]\d{0,4})\/local-survival-dirt\.html$/.exec(href);
  return parsed !== null && Number(parsed[1]) <= 65535;
}

function show(state, text) {
  status.dataset.state = state;
  status.textContent = text;
}

if (!exactPage(location.href)) {
  show("blocked", "This check only runs on its exact 127.0.0.1 test-harness page.");
} else {
  let owner = null;
  let used = false;
  leave.addEventListener("click", event => {
    if (!event.isTrusted || !owner?.verified || owner.leaving || !owner.session) return;
    if (owner.session.leave(event) === true) {
      owner.leaving = true;
      leave.disabled = true;
      show("leaving", "Leaving the local world…");
    }
  });
  join.disabled = false;
  show("idle", "Ready to join the disposable local world.");
  join.addEventListener("click", async event => {
    if (!event.isTrusted || used || owner !== null || !exactPage(location.href)) return;
    used = true;
    join.disabled = true;
    const current = { active:false, verified:false, leaving:false, session:null };
    owner = current;
    renderer.dataset.state = "awaiting-local-frame";
    show("connecting", "Joining the disposable local world…");
    const inspect = () => {
      if (owner !== current) return;
      const name = canvas.dataset.survivalDirtStage;
      const live = renderer.dataset.state === "ready" && renderer.dataset.renderer === "webgl2" &&
        canvas.dataset.fixtureRenderActive === "true" && Number(canvas.dataset.vertices) > 0;
      if (live && !current.active) {
        current.active = true;
        show("active", "Connected to the disposable local world.");
        if (document.activeElement === join || document.activeElement === document.body)
          canvas.focus({ preventScroll:true });
      }
      const step = current.active && live ? steps.get(name) : undefined;
      if (step !== undefined) {
        if (guidance.dataset.stage !== name) {
          guidance.dataset.stage = name;
          guidance.textContent = step;
        }
        guidance.hidden = false;
        if (name === "gameplay-verified" && !current.verified) {
          current.verified = true;
          leave.disabled = false;
          show("observing", "Gameplay verified. Observing the local connection until you leave or the time limit is reached.");
        }
      } else {
        guidance.hidden = true;
        delete guidance.dataset.stage;
        guidance.textContent = "";
      }
    };
    const observer = new MutationObserver(inspect);
    observer.observe(canvas, { attributes:true, attributeFilter:[
      "data-survival-dirt-stage", "data-fixture-render-active", "data-vertices",
    ] });
    observer.observe(renderer, { attributes:true, attributeFilter:["data-state", "data-renderer"] });

    try {
      const bindings = await import("./pkg/radio_rust_web.js");
      await bindings.default();
      if (owner !== current || !exactPage(location.href)) throw new Error("Local fixture location changed.");
      const session = bindings.probe_eagler_local_survival_dirt();
      if (typeof session?.done?.then !== "function" || typeof session?.leave !== "function") {
        throw new Error("Local fixture owner unavailable.");
      }
      current.session = session;
      inspect();
      await session.done;
      // Promise resolution alone is never enough to claim gameplay coverage.
      if (!current.verified) throw new Error("Browser did not observe the required gameplay stages.");
      show("closed", "Gameplay verified. Your browser left the local connection normally. Upstream closure was not verified.");
    } catch {
      show("error", current.verified
        ? "Browser gameplay checks were observed, but the local session ended with an error. Upstream closure was not verified."
        : "The local session ended before the browser could verify the full gameplay check.");
    } finally {
      observer.disconnect();
      leave.disabled = true;
      owner = null;
      guidance.hidden = true;
      delete guidance.dataset.stage;
      guidance.textContent = "";
      // One trusted attempt per operator process; no automatic rejoin.
    }
  });
}
