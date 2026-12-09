import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import vm from "node:vm";

const source = readFileSync(new URL("../local-preview.js", import.meta.url), "utf8")
  .replace('import("./pkg/radio_rust_web.js")', "fixtureImport()");
const settle = () => new Promise(resolve => setImmediate(resolve));

function mount(href = "http://127.0.0.1:5432/local-preview.html") {
  const body = {};
  const observers = new Set();
  const timers = new Map();
  const elements = new Map();
  let activeElement = body;
  let time = 0;
  let imports = 0;
  let heldImport;
  let sequence = 0;
  let sessions = [];
  for (const id of ["local-preview-join", "local-preview-leave", "local-preview-status", "status", "game"]) {
    const callbacks = new Map();
    const item = {
      dataset: {}, addEventListener: (name, fn) => callbacks.set(name, fn),
      focus: () => { activeElement = item; },
      click: isTrusted => callbacks.get("click")?.({isTrusted}),
    };
    elements.set(id, item);
  }
  vm.runInNewContext(source, {
    document: {body, get activeElement() { return activeElement; }, getElementById: id => elements.get(id)},
    location: {href},
    MutationObserver: class {
      constructor(callback) { this.callback = callback; }
      observe() { observers.add(this); }
      disconnect() { observers.delete(this); }
    },
    performance: {now: () => time},
    setTimeout: (callback, ms) => { timers.set(++sequence, {callback, at: time + ms}); return sequence; },
    clearTimeout: id => timers.delete(id),
    fixtureImport: async () => {
      ++imports;
      if (heldImport) await heldImport;
      return {
        default: async () => {},
        probe_eagler_local_preview: (...args) => {
          assert.deepEqual(args, []);
          let resolve, reject;
          const done = new Promise((ok, fail) => { resolve = ok; reject = fail; });
          const session = {done, resolve, reject, leaves: 0, leave: () => ++session.leaves};
          sessions.push(session);
          return session;
        },
      };
    },
  });
  return {
    join: elements.get("local-preview-join"), leave: elements.get("local-preview-leave"),
    status: elements.get("local-preview-status"), renderer: elements.get("status"), canvas: elements.get("game"),
    sessions, imports: () => imports, activeElement: () => activeElement,
    holdImport: () => {
      let release;
      heldImport = new Promise(resolve => { release = resolve; });
      return release;
    },
    paint: () => { for (const observer of observers) observer.callback(); },
    tick: ms => {
      time += ms;
      for (const [id, {callback, at}] of timers) {
        if (at <= time) { timers.delete(id); callback(); }
      }
    },
  };
}

test("only exact loopback path and trusted Join initialize the no-argument binder", async () => {
  for (const href of [
    "http://localhost:5432/local-preview.html",
    "http://127.0.0.1:5432/local-preview.html?server=x",
    "http://127.0.0.1:5432/local-preview.html#retry",
    "http://127.0.0.1:05432/local-preview.html",
    "http://127.0.0.1:65536/local-preview.html",
    "http://127.0.0.1:5432/local-play.html",
    "https://127.0.0.1:5432/local-preview.html",
  ]) {
    const app = mount(href);
    app.join.click(true);
    assert.equal(app.status.dataset.state, "blocked");
    assert.equal(app.imports(), 0);
  }
  const app = mount();
  app.join.click(false);
  assert.equal(app.imports(), 0);
  app.join.click(true);
  app.join.click(true);
  await settle();
  assert.equal(app.imports(), 1);
  assert.equal(app.sessions.length, 1);
});

test("readiness needs fresh nonempty owned draw; explicit clean Leave retires before fresh Join", async () => {
  const app = mount();
  Object.assign(app.renderer.dataset, {state: "ready", renderer: "webgl2"});
  Object.assign(app.canvas.dataset, {vertices: "36", fixtureRenderActive: "true"});
  app.join.click(true);
  await settle();
  app.paint();
  assert.equal(app.status.dataset.state, "connecting");
  Object.assign(app.renderer.dataset, {state: "ready", renderer: "webgl2"});
  Object.assign(app.canvas.dataset, {vertices: "36", fixtureRenderActive: "false"});
  app.paint();
  assert.equal(app.status.dataset.state, "connecting");
  Object.assign(app.canvas.dataset, {vertices: "0", fixtureRenderActive: "true"});
  app.paint();
  assert.equal(app.status.dataset.state, "connecting");
  app.canvas.dataset.vertices = "36";
  app.paint();
  assert.equal(app.status.dataset.state, "active");
  assert.equal(app.activeElement(), app.canvas);
  app.leave.click(false);
  assert.equal(app.sessions[0].leaves, 0);
  app.leave.click(true);
  app.leave.click(true);
  assert.equal(app.sessions[0].leaves, 1);
  assert.equal(app.status.dataset.state, "leaving");
  app.sessions[0].resolve("Direct local preview left");
  await settle();
  assert.equal(app.status.dataset.state, "closed");
  assert.equal(app.status.dataset.canJoin, "false");
  app.tick(4999);
  app.join.click(true);
  assert.equal(app.sessions.length, 1);
  app.tick(1);
  assert.equal(app.sessions.length, 1, "no automatic dial");
  assert.equal(app.status.dataset.canJoin, "true");
  app.join.click(true);
  await settle();
  assert.equal(app.sessions.length, 2);
  assert.equal(app.status.dataset.state, "connecting");
});

test("Leave during Wasm preparation never dials", async () => {
  const app = mount();
  const release = app.holdImport();
  app.join.click(true);
  app.leave.click(true);
  assert.equal(app.status.dataset.state, "leaving");
  release();
  await settle();
  assert.equal(app.status.dataset.state, "closed");
  assert.equal(app.sessions.length, 0);
});

test("unexpected or unclean settlement is not treated as a confirmed Leave", async () => {
  for (const callerLeft of [false, true]) {
    const app = mount();
    app.join.click(true);
    await settle();
    if (callerLeft) app.leave.click(true);
    app.sessions[0].reject(new Error("internal endpoint details"));
    await settle();
    assert.equal(app.status.dataset.state, "error");
    assert.equal(app.status.dataset.canJoin, "false");
    assert.doesNotMatch(app.status.textContent, /internal endpoint/);
    app.tick(5000);
    assert.equal(app.status.dataset.canJoin, "true");
    assert.equal(app.sessions.length, 1);
  }
});
