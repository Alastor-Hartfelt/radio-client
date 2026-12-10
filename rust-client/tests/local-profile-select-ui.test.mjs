import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {test} from 'node:test';
import vm from 'node:vm';

const url = new URL('../local-profile-select.js', import.meta.url);
const source = readFileSync(url, 'utf8').replace('import("./pkg/radio_rust_web.js")', 'fixtureImport()');
const exact = 'https://127.0.0.1:22000/local-profile-select.html';
const tick = () => new Promise(resolve => setImmediate(resolve));

function fixture({href = exact, secure = true, holdWarm = false} = {}) {
  const ids = ['local-join', 'local-leave', 'local-session-status', 'game', 'status', 'local-secure-region',
    'local-secure-profile-touch', 'local-secure-profile-touch-hint', 'local-profile-choice'];
  const observers = new Set(), sessions = [];
  let imports = 0, releaseWarm, focus;
  const body = {};
  focus = body;
  const warm = holdWarm ? new Promise(resolve => { releaseWarm = resolve; }) : Promise.resolve();
  const nodes = Object.fromEntries(ids.map(id => {
    const handlers = new Map();
    const attrs = new Map();
    if (id === 'game') attrs.set('aria-describedby', 'local-secure-profile-keys');
    const button = {
      dataset: {}, disabled: true, textContent: '', value: '', hidden: id.startsWith('local-secure-'),
      children: [],
      get firstElementChild() { return this.children[0] ?? null; },
      getAttribute(name) { return attrs.get(name) ?? null; },
      setAttribute(name, value) { attrs.set(name, value); },
      focus: () => { focus = button; },
      addEventListener(type, callback) { handlers.set(type, callback); },
      dispatch(type, isTrusted) {
        const event = {isTrusted, target: button, currentTarget: button};
        handlers.get(type)?.(event);
        event.currentTarget = null;
      },
      click(isTrusted) { this.dispatch('click', isTrusted); },
      choose(value, isTrusted = true) {
        this.value = value;
        this.dispatch('change', isTrusted);
      },
    };
    return [id, button];
  }));
  const [join, leave, status, canvas, renderer, region, touch, touchHint, choice] = ids.map(id => nodes[id]);
  const notify = () => { for (const observer of observers) observer.callback(); };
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
      return {default: () => warm, probe_eagler_local_profile_select(...args) {
        assert.equal(args.length, 1, 'send only the Event; never a profile value, transport, or identity');
        const [event] = args;
        assert.ok(event.isTrusted && event.target === join && event.currentTarget === join && !join.disabled);
        assert.equal(choice.disabled, false, 'Rust independently inspects the enabled canonical row');
        assert.equal(choice.value, 'owned-26-2');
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
  return {choice, join, leave, status, canvas, region, touch, touchHint, sessions, releaseWarm, get imports() { return imports; },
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


test('rejects noncanonical and insecure pages before loading any Wasm', async () => {
  for (const href of [exact + '?x', exact + '#x', exact.replace('127.0.0.1', 'localhost'),
    exact.replace(':22000', ':022000'), exact.replace(':22000', ':65536'),
    exact.replace(':22000', ':443'), exact.replace('https', 'http'),
    exact.replace('/local-profile-select.html', '/local-secure-profile.html')]) {
    const app = fixture({href});
    app.choice.choose('owned-26-2');
    app.join.click(true);
    await tick();
    assert.equal(app.status.dataset.state, 'blocked');
    assert.equal(app.imports, 0);
  }
  const app = fixture({secure: false});
  await tick();
  assert.equal(app.status.dataset.state, 'blocked');
  assert.equal(app.imports, 0);
});

test('one allowed row requires trusted selection and a separate trusted synchronous Join', async () => {
  const app = fixture({holdWarm:true});
  assert.equal(app.choice.disabled, true);
  assert.equal(app.join.disabled, true);
  app.choice.choose('owned-26-2');
  app.join.click(true);
  assert.equal(app.sessions.length, 0);
  app.choice.value = '';
  app.releaseWarm();
  await tick();
  assert.equal(app.imports, 1);
  assert.equal(app.choice.disabled, false);
  assert.equal(app.join.disabled, true);
  app.join.click(true);
  app.choice.choose('owned-26-2', false);
  app.join.click(true);
  assert.equal(app.sessions.length, 0);
  assert.equal(app.join.disabled, true);
  for (const unwanted of ['', 'Owned-26-2', 'elsewhere', '  owned-26-2 ']) {
    app.choice.choose(unwanted);
    app.join.click(true);
    assert.equal(app.sessions.length, 0);
    assert.equal(app.join.disabled, true);
  }
  app.choice.choose('owned-26-2');
  assert.equal(app.join.disabled, false);
  assert.equal(app.sessions.length, 0, 'changing selection never opens a session');
  app.join.click(false);
  assert.equal(app.sessions.length, 0);
  app.choice.value = 'other';
  app.join.click(true);
  assert.equal(app.sessions.length, 0, 'click rechecks the current exact choice');
  app.choice.choose('owned-26-2');
  app.join.click(true);
  app.join.click(true);
  assert.equal(app.sessions.length, 1);
  assert.equal(app.choice.disabled, true);
  assert.equal(app.join.disabled, true);
});

test('retains secure draw, chunk and optional touch gates, one trusted Leave', async () => {
  const app = fixture();
  await tick();
  app.choice.choose('owned-26-2');
  app.join.click(true);
  app.mount();
  for (const frame of [{owned:false}, {rendererKind:'webgpu'}, {frameActive:false}, {vertices:'0'}]) {
    app.frame({...frame, chunk:'0,0'});
    app.leave.click(true);
    assert.equal(app.leave.disabled, true);
    assert.equal(app.status.dataset.state, 'connecting');
    assert.equal(app.touch.hidden, true);
    assert.equal(app.region.hidden, true);
  }
  app.frame({chunk:'0,1'});
  assert.equal(app.status.dataset.state, 'active');
  assert.equal(app.touch.hidden, false);
  assert.equal(app.region.textContent, 'Rendered chunk: 0, 1');
  assert.equal(app.canvas.getAttribute('aria-describedby'), 'local-secure-profile-keys local-secure-profile-touch-hint');
  app.mount({actions:['forward','back','left','right','jump']});
  assert.equal(app.touch.hidden, true);
  app.mount({state:'disconnected'});
  assert.equal(app.touch.hidden, true);
  app.mount();
  assert.equal(app.touchHint.hidden,false);
  app.frame({owned:false,chunk:'0,0'});
  assert.equal(app.touch.hidden,true);
  assert.equal(app.region.hidden,true);
  app.frame({chunk:'0,0'});
  app.leave.click(false);
  assert.equal(app.sessions[0].leaves,0);
  app.leave.click(true);
  app.leave.click(true);
  assert.equal(app.sessions[0].leaves,1);
  assert.equal(app.touchHint.hidden,true);
  app.sessions[0].resolve('Direct local secure profile left');
  await tick();
  assert.equal(app.status.dataset.state,'closed');
  assert.match(app.status.textContent,/upstream close was not verified/);
  assert.equal(app.canvas.dataset.secureProfileReady,undefined);
  assert.equal(app.choice.disabled,true);
  app.choice.choose('owned-26-2');
  app.join.click(true);
  assert.equal(app.sessions.length,1);
});

test('unrequested or wrong Leave result rejects permanently on this document', async () => {
  for (const [requested,result] of [[false,'Direct local secure profile left'],[true,'unexpected']]) {
    const app = fixture();
    await tick();
    app.choice.choose('owned-26-2');
    app.join.click(true);
    app.frame();
    if (requested) app.leave.click(true);
    app.sessions[0].resolve(result);
    await tick();
    assert.equal(app.status.dataset.state,'error');
    assert.equal(app.status.dataset.canJoin,'false');
    app.join.click(true);
    assert.equal(app.sessions.length,1);
  }
});

test('static selector is one sealed row and offers no endpoint or identity input', () => {
  const html = readFileSync(new URL('../local-profile-select.html', import.meta.url),'utf8');
  assert.match(html, /<label for="local-profile-choice">Local profile<[/]label>/);
  const options = [...html.matchAll(/<option value="([^"]*)"[^>]*>/g)].map(match => match[1]);
  assert.deepEqual(options,['','owned-26-2']);
  assert.match(html, /<option value="" selected disabled>/);
  assert.ok(html.includes('<script type="module" src="./local-profile-select.js">'));
  assert.doesNotMatch(html, /<input|<form|<style|\sstyle=/i);
  assert.doesNotMatch(source, /\bfetch\s*[(]|new\s+URL\s*[(]|new\s+WebSocket\s*[(]/);
});
