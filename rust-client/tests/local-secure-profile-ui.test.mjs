import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {test} from 'node:test';
import vm from 'node:vm';

const url = new URL('../local-secure-profile.js', import.meta.url);
const source = readFileSync(url, 'utf8').replace('import("./pkg/radio_rust_web.js")', 'fixtureImport()');
const exact = 'https://127.0.0.1:22000/local-secure-profile.html';
const tick = () => new Promise(resolve => setImmediate(resolve));

function fixture({href = exact, secure = true, holdWarm = false} = {}) {
  const ids = ['local-join', 'local-leave', 'local-session-status', 'game', 'status', 'local-secure-region'];
  const observers = new Set(), sessions = [];
  let imports = 0, releaseWarm, focus;
  const body = {};
  focus = body;
  const warm = holdWarm ? new Promise(resolve => { releaseWarm = resolve; }) : Promise.resolve();
  const nodes = Object.fromEntries(ids.map(id => {
    let handler;
    const button = {
      dataset: {}, disabled: true, textContent: '',
      focus: () => { focus = button; },
      addEventListener(type, callback) { assert.equal(type, 'click'); handler = callback; },
      click(isTrusted) {
        const event = {isTrusted, target: button, currentTarget: button};
        handler?.(event);
        event.currentTarget = null;
      },
    };
    return [id, button];
  }));
  const [join, leave, status, canvas, renderer, region] = ids.map(id => nodes[id]);
  vm.runInNewContext(source, {
    location: {href}, isSecureContext: secure,
    document: {body, get activeElement() { return focus; }, getElementById: id => nodes[id]},
    MutationObserver: class {
      constructor(callback) { this.callback = callback; }
      observe() { observers.add(this); }
      disconnect() { observers.delete(this); }
    },
    fixtureImport: async () => {
      ++imports;
      return {default: () => warm, probe_eagler_local_secure_profile(event) {
        assert.ok(event.isTrusted && event.target === join && event.currentTarget === join && !join.disabled);
        let resolve, reject, leaves = 0;
        const done = new Promise((ok, fail) => { resolve = ok; reject = fail; });
        sessions.push({resolve, reject, get leaves() { return leaves; }});
        return {done, leave(event) {
          assert.ok(event.isTrusted && event.target === leave && event.currentTarget === leave && !leave.disabled);
          ++leaves;
          return true;
        }};
      }};
    },
  });
  return {join, leave, status, canvas, region, sessions, releaseWarm, get imports() { return imports; },
    frame({owned = true, rendererKind = 'webgl2', vertices = '36', chunk} = {}) {
      Object.assign(renderer.dataset, {state: 'ready', renderer: rendererKind});
      Object.assign(canvas.dataset, {fixtureRenderActive: 'true', vertices});
      if (owned) canvas.dataset.secureProfileReady = 'true';
      else delete canvas.dataset.secureProfileReady;
      if (chunk !== undefined) canvas.dataset.secureProfileChunk = chunk;
      else delete canvas.dataset.secureProfileChunk;
      for (const observer of observers) observer.callback();
    },
  };
}

test('rejects noncanonical or nonsecure pages before loading Wasm', async () => {
  const invalid = [
    exact + '?x', exact + '#x', exact.replace('127.0.0.1', 'localhost'),
    exact.replace(':22000', ':022000'), exact.replace(':22000', ':65536'),
    exact.replace(':22000', ':443'), exact.replace('https', 'http'),
  ].map(href => ({href}));
  for (const options of [...invalid, {secure:false}]) {
    const app = fixture(options);
    app.join.click(true);
    await tick();
    assert.equal(app.status.dataset.state, 'blocked');
    assert.equal(app.imports, 0);
  }
});

test('one trusted Join/Leave, only after a matching real-renderer-ready signal', async () => {
  const app = fixture({holdWarm:true});
  assert.equal(app.join.disabled, true);
  app.join.click(true);
  assert.equal(app.sessions.length, 0);
  app.releaseWarm();
  await tick();
  app.join.click(false);
  app.join.click(true);
  app.join.click(true);
  assert.equal(app.sessions.length, 1);
  assert.equal(app.status.dataset.state, 'connecting');
  for (const frame of [{owned:false}, {rendererKind:'webgpu'}, {vertices:'0'}]) {
    app.frame(frame);
    app.leave.click(true);
    assert.equal(app.status.dataset.state, 'connecting');
    assert.equal(app.leave.disabled, true);
    assert.equal(app.sessions[0].leaves, 0);
  }
  app.frame();
  assert.equal(app.status.dataset.state, 'active');
  app.leave.click(false);
  app.leave.click(true);
  app.leave.click(true);
  assert.equal(app.sessions[0].leaves, 1);
  app.sessions[0].resolve('Direct local secure profile left');
  await tick();
  assert.equal(app.status.dataset.state, 'closed');
  assert.match(app.status.textContent, /upstream close was not verified/);
  assert.equal(app.join.disabled, true);
  assert.equal(app.canvas.dataset.vertices, undefined);
  assert.equal(app.canvas.dataset.fixtureRenderActive, undefined);
  assert.equal(app.canvas.dataset.secureProfileReady, undefined);
  app.join.click(true);
  assert.equal(app.sessions.length, 1);
});

test('an unsolicited or wrong session result stays a failure', async () => {
  for (const [requested, result] of [
    [false, 'Direct local secure profile left'],
    [true, 'wrong native result'],
  ]) {
    const app = fixture();
    await tick();
    app.join.click(true);
    app.frame();
    if (requested) app.leave.click(true);
    app.sessions[0].resolve(result);
    await tick();
    assert.equal(app.status.dataset.state, 'error');
    assert.equal(app.status.dataset.canJoin, 'false');
    assert.equal(app.leave.disabled, true);
  }
});

test('only labels a bounded renderer-owned chunk and clears it on lost readiness or Leave', async () => {
  const app = fixture();
  await tick();
  app.join.click(true);
  app.frame({owned:false,chunk:'0,0'});
  assert.equal(app.region.hidden, true);
  app.frame({chunk:'0,0'});
  assert.equal(app.region.hidden, false);
  assert.equal(app.region.textContent, 'Rendered chunk: 0, 0');
  app.frame({chunk:'0,1'});
  assert.equal(app.region.textContent, 'Rendered chunk: 0, 1');
  app.frame({chunk:'arbitrary'});
  assert.equal(app.region.hidden, true);
  app.frame({owned:false,chunk:'0,1'});
  assert.equal(app.region.hidden, true);
  app.frame({chunk:'0,0'});
  app.leave.click(true);
  app.sessions[0].resolve('Direct local secure profile left');
  await tick();
  assert.equal(app.region.hidden, true);
  assert.equal(app.region.textContent, '');
});
