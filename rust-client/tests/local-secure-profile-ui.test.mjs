import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {test} from 'node:test';
import vm from 'node:vm';

const url = new URL('../local-secure-profile.js', import.meta.url);
const source = readFileSync(url, 'utf8').replace('import("./pkg/radio_rust_web.js")', 'fixtureImport()');
const exact = 'https://127.0.0.1:22000/local-secure-profile.html';
const tick = () => new Promise(resolve => setImmediate(resolve));

function fixture({href = exact, secure = true, holdWarm = false} = {}) {
  const ids = ['local-join', 'local-leave', 'local-session-status', 'game', 'status', 'local-secure-region',
    'local-secure-profile-touch', 'local-secure-profile-touch-hint', 'local-preview-inventory'];
  const observers = new Set(), sessions = [], scheduled = [];
  let imports = 0, releaseWarm, focus, rejoinReady = false;
  const body = {};
  focus = body;
  const warm = holdWarm ? new Promise(resolve => { releaseWarm = resolve; }) : Promise.resolve();
  const nodes = Object.fromEntries(ids.map(id => {
    let handler;
    const attrs = new Map();
    if (id === 'game') attrs.set('aria-describedby', 'local-secure-profile-keys');
    const button = {
      dataset: {}, disabled: true, textContent: '', hidden: id.startsWith('local-secure-') || id === 'local-preview-inventory',
      children: [],
      get firstElementChild() { return this.children[0] ?? null; },
      getAttribute(name) { return attrs.get(name) ?? null; },
      setAttribute(name, value) { attrs.set(name, value); },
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
  const [join, leave, status, canvas, renderer, region, touch, touchHint, inventory] = ids.map(id => nodes[id]);
  const notify = () => { for (const observer of observers) observer.callback(); };
  vm.runInNewContext(source, {
    location: {href}, isSecureContext: secure,
    setTimeout(callback, ms) { assert.equal(ms, 100); scheduled.push(callback); },
    document: {body, get activeElement() { return focus; }, getElementById: id => nodes[id]},
    MutationObserver: class {
      constructor(callback) { this.callback = callback; }
      observe() { observers.add(this); }
      disconnect() { observers.delete(this); }
    },
    fixtureImport: async () => {
      ++imports;
      return {default: () => warm, can_rejoin_local_secure_profile: () => rejoinReady, probe_eagler_local_secure_profile(event) {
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
  return {join, leave, status, canvas, region, touch, touchHint, inventory, sessions, releaseWarm, get imports() { return imports; },
    allowRejoin(value) { rejoinReady = value; },
    nextTimer() { scheduled.shift()?.(); },
    frame({owned = true, rendererKind = 'webgl2', frameActive = true, vertices = '36', chunk} = {}) {
      Object.assign(renderer.dataset, {state: 'ready', renderer: rendererKind});
      Object.assign(canvas.dataset, {fixtureRenderActive: String(frameActive), vertices});
      if (owned) canvas.dataset.secureProfileReady = 'true';
      else delete canvas.dataset.secureProfileReady;
      if (chunk !== undefined) canvas.dataset.secureProfileChunk = chunk;
      else delete canvas.dataset.secureProfileChunk;
      notify();
    },
    mount({mode = 'secure-readonly-profile', state = 'enabled', id = 'fixture-touch-controls',
      actions = ['forward','back','left','right'], duplicates = false, malformedId = false} = {}) {
      const buttons = actions.map(action => ({dataset:{action}, id:'fixture-touch-' + action}));
      if (malformedId) buttons[0].id = 'not-owned';
      const panel = {id, dataset:{mode,state}, querySelectorAll(selector) {
        assert.equal(selector, 'button');
        return buttons;
      }};
      touch.children = duplicates ? [panel, {...panel}] : [panel];
      notify();
    },
    unmount() { touch.children = []; notify(); },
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

test('only a Rust-earned second trusted Join can start, never a third', async () => {
  const app = fixture();
  await tick();
  app.join.click(true);
  app.frame();
  app.inventory.open = true;
  app.leave.click(true);
  app.sessions[0].resolve('Direct local secure profile left');
  await tick();
  app.nextTimer();
  assert.equal(app.join.disabled, true);
  app.allowRejoin(true);
  app.nextTimer();
  assert.equal(app.join.disabled, false);
  assert.match(app.join.textContent, /Rejoin/);
  app.join.click(false);
  assert.equal(app.sessions.length, 1);
  app.join.click(true);
  assert.equal(app.sessions.length, 2);
  assert.equal(app.canvas.dataset.secureProfileReady, undefined);
  assert.equal(app.inventory.open, false);
  assert.equal(app.inventory.hidden, true);
  assert.equal(app.leave.disabled, true);
  app.frame();
  app.leave.click(true);
  app.sessions[1].resolve('Direct local secure profile left');
  await tick();
  app.nextTimer();
  assert.equal(app.join.disabled, true);
  app.join.click(true);
  assert.equal(app.sessions.length, 2);
});

test('secure inventory cannot outlive a signed visible frame or Leave', async () => {
  const app = fixture();
  await tick();
  assert.equal(app.inventory.hidden, true);
  app.join.click(true);
  app.frame({owned:false});
  assert.equal(app.inventory.hidden, true);
  app.frame();
  assert.equal(app.inventory.hidden, false);
  app.inventory.open = true;
  app.frame({frameActive:false});
  assert.equal(app.inventory.hidden, true);
  app.frame();
  app.leave.click(true);
  assert.equal(app.inventory.hidden, true);
  assert.equal(app.inventory.open, false);
  app.sessions[0].resolve('Direct local secure profile left');
  await tick();
  assert.equal(app.inventory.hidden, true);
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


test('secure touch instructions require current ownership and exactly four mounted readonly directions', async () => {
  const app = fixture();
  const keyboard = 'local-secure-profile-keys';
  const expectTouch = shown => {
    assert.equal(app.touch.hidden, !shown);
    assert.equal(app.touchHint.hidden, !shown);
    assert.equal(app.canvas.getAttribute('aria-describedby'),
      shown ? keyboard + ' local-secure-profile-touch-hint' : keyboard);
  };
  app.mount();
  expectTouch(false);
  await tick();
  app.join.click(false);
  expectTouch(false);
  app.join.click(true);
  assert.equal(app.status.dataset.state, 'connecting');
  for (const nonowned of [{owned:false}, {rendererKind:'webgpu'}, {frameActive:false}, {vertices:'0'}]) {
    app.frame(nonowned);
    expectTouch(false);
  }
  app.frame(); // Current ready frame can arrive with its panel already mounted.
  expectTouch(true);
  for (const malformed of [
    {mode:'readonly-preview'}, {id:'not-current-mount'}, {duplicates:true},
    {actions:['forward','back','left']}, {actions:['forward','back','left','left']},
    {actions:['forward','back','left','right','jump']}, {state:'disconnected'},
    {malformedId:true},
  ]) {
    app.mount(malformed);
    expectTouch(false);
  }
  app.mount(); // A late native mount updates an already active lifetime.
  expectTouch(true);
  app.unmount();
  expectTouch(false);
  app.mount();
  expectTouch(true);
  app.frame({owned:false});
  expectTouch(false);
  app.frame();
  expectTouch(true);
  app.leave.click(false);
  expectTouch(true);
  app.leave.click(true);
  expectTouch(false);
  app.mount();
  app.frame();
  expectTouch(false);
  app.sessions[0].resolve('Direct local secure profile left');
  await tick();
  expectTouch(false);
});

test('touch availability retires on unexpected session failure', async () => {
  const app = fixture();
  await tick();
  app.join.click(true);
  app.frame();
  app.mount();
  assert.equal(app.touch.hidden, false);
  app.sessions[0].reject(Error('fixture ended'));
  await tick();
  assert.equal(app.status.dataset.state, 'error');
  assert.equal(app.touch.hidden, true);
  assert.equal(app.touchHint.hidden, true);
  app.frame();
  app.mount();
  assert.equal(app.touch.hidden, true);
});

test('package markup and external style keep the secure touch surface distinct from desktop', () => {
  const html = readFileSync(new URL('../local-secure-profile.html', import.meta.url), 'utf8');
  const css = readFileSync(new URL('../local-creative-roundtrip.css', import.meta.url), 'utf8');
  assert.match(html, /<canvas[^>]+data-secure-profile-canvas[^>]+aria-describedby="local-secure-profile-keys"/);
  assert.match(html, /<div id="local-secure-profile-touch" hidden><\/div>/);
  assert.match(html, /id="local-secure-profile-touch-hint" class="detail" hidden/);
  assert.match(html, /WASD or the arrow keys/);
  assert.match(html, /<link rel="stylesheet" href="\.\/local-creative-roundtrip\.css">/);
  assert.doesNotMatch(html, /<style(?:\s|>)|\sstyle=/);
  const secure = css.slice(css.indexOf('/* The secure read-only'));
  assert.match(secure, /min-inline-size:44px; min-block-size:44px/);
  assert.match(secure, /\[data-held="true"\][\s\S]*?:focus-visible/);
  assert.match(secure, /#game\[data-secure-profile-canvas\]\[data-fixture-render-active="true"\]\[data-secure-profile-ready="true"\]\[data-touch-look-enabled="true"\]\s*\{\s*touch-action:none/);
  assert.doesNotMatch(secure, /data-action="jump"/);
});
