const join = document.getElementById("local-join");
const status = document.getElementById("local-session-status");
const guidance = document.getElementById("local-creative-stage");
const canvas = document.getElementById("game");
const renderer = document.getElementById("status");

const steps = new Map([
  ["closed-wall", "Hold W to approach the closed wall until it stops you."],
  ["retreat", "Release W. Hold S to back away from the wall, then release S."],
  ["break-aim", "Keep the view centered and left-click once to request the break."],
  ["breaking", "Wait for the server to confirm the break and the opening to render."],
  ["north", "Hold W to walk through the opening, then release W."],
  ["south", "Hold S to return through the opening, then release S."],
  ["place-aim", "Keep the view centered and right-click once to request the replacement."],
  ["placing", "Wait for the server to confirm the replacement and the wall to render."],
  ["reblocked-wall", "Hold W again to check that the restored wall stops you."],
  ["gameplay-verified", "The browser observed the break, passage, replacement, and restored collision. Waiting for the local session to end."],
]);

function exactPage(href) {
  const parsed = /^http:\/\/127\.0\.0\.1:([1-9]\d{0,4})\/local-creative-roundtrip\.html$/.exec(href);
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
  join.disabled = false;
  show("idle", "Ready to join the disposable local world.");
  join.addEventListener("click", async event => {
    if (!event.isTrusted || used || owner !== null || !exactPage(location.href)) return;
    used = true;
    join.disabled = true;
    const current = { active:false, verified:false };
    owner = current;
    renderer.dataset.state = "awaiting-local-frame";
    show("connecting", "Joining the disposable local world…");
    const inspect = () => {
      if (owner !== current) return;
      const name = canvas.dataset.creativeRoundtripStage;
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
        if (name === "gameplay-verified") current.verified = true;
      } else {
        guidance.hidden = true;
        delete guidance.dataset.stage;
        guidance.textContent = "";
      }
    };
    const observer = new MutationObserver(inspect);
    observer.observe(canvas, { attributes:true, attributeFilter:[
      "data-creative-roundtrip-stage", "data-fixture-render-active", "data-vertices",
    ] });
    observer.observe(renderer, { attributes:true, attributeFilter:["data-state", "data-renderer"] });

    try {
      const bindings = await import("./pkg/radio_rust_web.js");
      await bindings.default();
      if (owner !== current || !exactPage(location.href)) throw new Error("Local fixture location changed.");
      const session = bindings.probe_eagler_local_creative_roundtrip();
      if (typeof session?.done?.then !== "function") throw new Error("Local fixture owner unavailable.");
      inspect();
      await session.done;
      // Promise resolution alone is never enough to claim gameplay coverage.
      if (!current.verified) throw new Error("Browser did not observe the required gameplay stages.");
      show("closed", "Browser gameplay checks verified. The local session ended; this does not verify upstream closure.");
    } catch {
      show("error", current.verified
        ? "Browser gameplay checks were observed, but the local session ended with an error. Upstream closure was not verified."
        : "The local session ended before the browser could verify the full gameplay check.");
    } finally {
      observer.disconnect();
      owner = null;
      guidance.hidden = true;
      delete guidance.dataset.stage;
      guidance.textContent = "";
      // One trusted attempt per operator process; no automatic rejoin.
    }
  });
}
