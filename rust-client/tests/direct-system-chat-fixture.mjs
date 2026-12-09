// Packaged Chromium against a synthetic Direct EaglerX v5 protocol-776 peer.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { setTimeout as delay } from 'node:timers/promises';
import { chromium } from 'playwright';
import { WebSocketServer } from 'ws';
import {
  createDirectInteractivePeer, directInteractiveUsername, expectedDirectInteractiveTrace,
} from './direct-interactive-peer.mjs';

const host = '127.0.0.1';
const malformed = process.argv.includes('--malformed');
const paths = ['/chat-first', '/chat-default', '/chat-reconnect'];
const badPath = '/chat-malformed-actionbar';
const mime = new Map([
  ['/pkg/radio_rust_web.js', 'text/javascript'],
  ['/pkg/radio_rust_web_bg.wasm', 'application/wasm'],
]);
const errors = [];
const sessions = new Map();
let documents = 0;
const site = createServer(async ({ url }, reply) => {
  if (url === '/') {
    ++documents;
    return reply.writeHead(200, { 'Content-Type': 'text/html' }).end(
      '<!doctype html><p id="status"></p><canvas id="game" tabindex="0" style="display:block;width:640px;height:400px"></canvas>',
    );
  }
  if (!mime.has(url)) return reply.writeHead(404).end();
  try {
    const bytes = await readFile(new URL('../site' + url, import.meta.url));
    reply.writeHead(200, { 'Content-Type': mime.get(url) }).end(bytes);
  } catch { reply.writeHead(500).end(); }
});
const relay = new WebSocketServer({ noServer: true, maxPayload: 4096 });
site.on('upgrade', (request, socket, head) => {
  if ((!paths.includes(request.url) && !(malformed && request.url === badPath)) || sessions.has(request.url) ||
      request.headers.origin !== `http://${host}:${site.address().port}`) return socket.destroy();
  relay.handleUpgrade(request, socket, head, ws => relay.emit('connection', ws, request.url));
});
relay.on('connection', (socket, path) => {
  const peer = createDirectInteractivePeer({ send: bytes => socket.send(bytes) });
  const raw = [];
  const entry = { peer, socket, raw, rejected: false };
  sessions.set(path, entry);
  socket.on('error', error => errors.push(error.message));
  socket.on('message', (bytes, binary) => {
    try {
      assert.ok(raw.length < 120, 'unexpected excess serverbound packets');
      raw.push(Buffer.from(bytes));
      peer.receive(bytes, binary); // No permissive handler, including for any chat or acknowledgment.
    } catch (error) { errors.push(error.message); socket.close(1002, 'unexpected fixture packet'); }
  });
  socket.once('close', (code, reason) => {
    if (path === badPath && entry.rejecting) { entry.rejected = true; return; }
    try { peer.observeClose(code, reason); }
    catch (error) { errors.push(error.message); }
  });
});

// Exact network NBT tags (anonymous roots, signed big-endian collection lengths).
function nbtString(text) {
  const raw = Buffer.from(text, 'ascii');
  assert.equal(raw.toString('ascii'), text);
  const size = Buffer.alloc(2);
  size.writeUInt16BE(raw.length);
  return Buffer.concat([size, raw]);
}
const field = (tag, name, bytes) => Buffer.concat([Buffer.from([tag]), nbtString(name), bytes]);
const textField = (name, text) => field(8, name, nbtString(text));
const compound = (...fields) => Buffer.concat([...fields, Buffer.from([0])]);
const rootCompound = (...fields) => Buffer.concat([Buffer.from([10]), compound(...fields)]);
const literal = text => Buffer.concat([Buffer.from([8]), nbtString(text)]);
function extras(...children) {
  const head = Buffer.alloc(5);
  head[0] = 10;
  head.writeInt32BE(children.length, 1);
  return field(9, 'extra', Buffer.concat([head, ...children]));
}
const system = (root, overlay = 0) => Buffer.concat([Buffer.from([0x79]), root, Buffer.from([overlay])]);
const actionBar = root => Buffer.concat([Buffer.from([0x57]), root]);
const delimiter = Buffer.from([0x00]);

async function until(check, label) {
  const deadline = performance.now() + 4500;
  do {
    assert.deepEqual(errors, [], label);
    if (await check()) return;
    await delay(12);
  } while (performance.now() < deadline);
  assert.deepEqual(errors, [], label);
  assert.fail(label);
}

async function settle(promise) {
  const abort = new AbortController();
  try {
    return await Promise.race([promise, delay(5000, null, { signal: abort.signal }).then(() => assert.fail('Direct chat session did not retire'))]);
  } finally { abort.abort(); }
}

await new Promise((resolve, reject) => { site.once('error', reject); site.listen(0, host, resolve); });
const origin = `http://${host}:${site.address().port}`;
let browser;
try {
  browser = await chromium.launch({
    args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'],
  });
  const page = await browser.newPage({ viewport: { width: 860, height: 620 } });
  page.on('pageerror', error => errors.push(error.message));
  page.on('popup', () => errors.push('server text opened a popup'));
  await page.route('**/*', route => {
    const url = new URL(route.request().url());
    if (url.origin === origin && (url.pathname === '/' || mime.has(url.pathname))) return route.continue();
    errors.push('server text caused an unexpected HTTP request');
    return route.abort();
  });
  await page.goto(origin);
  const canvas = page.locator('#game');
  const chat = page.locator('#fixture-system-chat');
  const lines = chat.locator(':scope > li');
  const overlay = page.locator('#fixture-action-bar');
  const assertClear = async () => {
    await until(async () => await overlay.isHidden() && (await overlay.textContent()) === '', 'action bar not explicitly cleared');
  };
  const hasLines = async expected => {
    await until(async () => JSON.stringify(await lines.allTextContents()) === JSON.stringify(expected), 'unexpected literal chat lines');
  };
  const open = async (path, show) => {
    await page.evaluate(async ({ url, username, show }) => {
      const wasm = await import('/pkg/radio_rust_web.js');
      if (!globalThis.chatTestModuleReady) {
        await wasm.default();
        globalThis.chatTestModuleReady = true;
        globalThis.firstChatCanvas = document.querySelector('#game');
      }
      if (show && typeof wasm.probe_eagler_local_system_chat !== 'function') throw new Error('chat fixture export unavailable');
      globalThis.chatTestDone = (show ? wasm.probe_eagler_local_system_chat : wasm.probe_eagler_local_interactive)(url, username)
        .then(ok => ({ ok }), error => ({ error: String(error) }));
    }, { url: origin.replace(/^http:/, 'ws:') + path, username: directInteractiveUsername, show });
    await until(async () => {
      const entry = sessions.get(path);
      return entry?.peer.chunkAcks === 1 && entry.peer.keepAliveReplies === 1 &&
        await canvas.getAttribute('data-fixture-render-active') === 'true';
    }, 'fixture terrain and heartbeat unavailable');
    const entry = sessions.get(path);
    assert.deepEqual(entry.peer.trace, expectedDirectInteractiveTrace());
    assert.equal(await page.evaluate(() => firstChatCanvas === document.querySelector('#game')), true);
    return entry;
  };
  async function fence(entry) {
    const count = entry.peer.keepAliveReplies + 1;
    const before = entry.raw.length;
    entry.peer.keepAlive();
    await until(() => entry.peer.keepAliveReplies === count, 'missing exact wire heartbeat');
    assert.deepEqual(entry.raw.slice(before).map(bytes => bytes[0]), [0x1c], 'server text must not emit chat or ACK traffic');
  }
  const send = (entry, ...packets) => packets.forEach(packet => entry.peer.sendPlay(packet));
  async function moveAndClose(entry) {
    await canvas.focus();
    await page.keyboard.down('w');
    try {
      await until(() => entry.peer.movement.some(sample => sample.z < 11.97), 'trusted W did not reach the strict Play peer');
    } finally { await page.keyboard.up('w'); }
    entry.socket.close(1000, 'literal chat fixture complete');
    assert.deepEqual(await settle(page.evaluate(() => globalThis.chatTestDone)),
      { ok: 'Synthetic direct EaglerX interactive session completed' });
    await until(() => entry.peer.closed?.code === 1000, 'normal close handshake not observed');
    assert.equal(await chat.count(), 0);
    assert.equal(await overlay.count(), 0);
    assert.equal(await canvas.getAttribute('data-fixture-render-active'), 'false');
  }

  const first = await open(paths[0], true);
  await until(async () => await chat.count() === 1 && await overlay.count() === 1, 'owned chat panels not mounted');
  await hasLines([]);
  await assertClear();
  const markup = '<b>literal</b><img src="/fixture-forbidden">';
  const nested = rootCompound(textField('text', 'Fixture '), extras(
    compound(textField('text', 'nested '), extras(compound(textField('text', markup)))),
  ));
  const displayText = 'Fixture nested ' + markup;
  send(first, system(nested));
  await hasLines([displayText]);
  assert.equal(await chat.locator('b, img, a, button, input').count(), 0, 'literal text must not create markup or controls');
  assert.equal(await chat.locator('[href], [src], [tabindex], [onclick]').count(), 0);
  await fence(first);

  const click = field(10, 'click_event', compound(
    textField('action', 'open_url'), textField('url', origin + '/fixture-forbidden'),
  ));
  const hover = field(10, 'hover_event', compound(
    textField('action', 'show_text'), field(10, 'value', compound(textField('text', 'hidden hover'))),
  ));
  send(first,
    system(rootCompound(textField('text', 'DROP CLICK'), extras(compound(textField('text', ' nested'), click)))),
    system(rootCompound(textField('text', 'DROP HOVER'), hover)),
    system(rootCompound(textField('translate', 'fixture.invalid.translation'))));
  await fence(first);
  await hasLines([displayText]);
  assert.equal(await page.getByText(/DROP (CLICK|HOVER)|hidden hover|fixture\.invalid\.translation/).count(), 0);

  send(first, system(literal('first action'), 1));
  await until(async () => await overlay.isVisible() && (await overlay.textContent()) === 'first action',
    'System Chat overlay route not visible');
  await hasLines([displayText]);
  send(first, actionBar(literal('replacement action')));
  await until(async () => (await overlay.textContent()) === 'replacement action', 'dedicated action bar must replace overlay');
  send(first, system(rootCompound(textField('text', 'DROP OVERLAY'), click), 1));
  await fence(first);
  assert.equal(await overlay.textContent(), 'replacement action', 'unsupported overlay must not replace valid text');
  send(first, actionBar(literal('')));
  await assertClear();
  send(first, actionBar(literal('dedicated action')));
  await until(async () => await overlay.isVisible() && (await overlay.textContent()) === 'dedicated action',
    'dedicated action bar not visible after clear');
  send(first, system(literal(''), 1));
  await assertClear();
  await hasLines([displayText]);
  await fence(first);

  send(first, delimiter, system(literal('Bundled system')), actionBar(literal('Bundled action')));
  const ticked = await page.evaluate(() => new Promise(resolve => {
    let frame;
    const timeout = setTimeout(() => { cancelAnimationFrame(frame); resolve(false); }, 2000);
    frame = requestAnimationFrame(() => {
      frame = requestAnimationFrame(() => { clearTimeout(timeout); resolve(true); });
    });
  }));
  assert.ok(ticked, 'browser input/render callbacks did not run');
  await hasLines([displayText]);
  await assertClear();
  send(first, delimiter);
  await hasLines([displayText, 'Bundled system']);
  await until(async () => await overlay.isVisible() && await overlay.textContent() === 'Bundled action',
    'completed Play bundle did not publish chat and overlay');
  send(first, actionBar(literal('')));
  await assertClear();
  await fence(first);

  const numbered = Array.from({ length: 10 }, (_, i) => `Ring ${i + 1}`);
  send(first, ...numbered.map(line => system(literal(line))));
  await hasLines(numbered.slice(-8));
  assert.equal(await lines.count(), 8, 'bounded oldest-first ring');
  await fence(first);
  await moveAndClose(first);

  const defaults = await open(paths[1], false);
  send(defaults, system(literal('Default chat forbidden')), system(literal('Default overlay forbidden'), 1),
    actionBar(literal('Default action bar forbidden')));
  await fence(defaults);
  assert.equal(await chat.count(), 0);
  assert.equal(await overlay.count(), 0);
  assert.equal(await page.getByText(/Default .* forbidden/).count(), 0);
  await moveAndClose(defaults);

  if (malformed) {
    const broken = await open(badPath, true);
    send(broken, system(literal('This old session must vanish')), actionBar(literal('Old active action')));
    await hasLines(['This old session must vanish']);
    await until(async () => await overlay.isVisible() && await overlay.textContent() === 'Old active action',
      'prior valid overlay was not visible before the malformed packet');
    await fence(broken);
    const before = broken.raw.length;
    await overlay.evaluate(element => {
      globalThis.invalidActionObserved = false;
      const observer = new MutationObserver(records => {
        const marker = 'Do not publish malformed payload';
        if (element.textContent.includes(marker) || records.some(record =>
          [...record.addedNodes].some(node => node.textContent.includes(marker)))) {
          globalThis.invalidActionObserved = true;
        }
      });
      observer.observe(element, { subtree: true, childList: true, characterData: true });
    });
    broken.rejecting = true;
    // Dedicated Action Bar is exactly TEXT, without the System Chat bool.
    send(broken, Buffer.concat([actionBar(literal('Do not publish malformed payload')), Buffer.from([1])]));
    const rejected = await settle(page.evaluate(() => globalThis.chatTestDone));
    assert.equal(rejected.ok, undefined, 'invalid Action Bar must not resolve as clean interactive completion');
    assert.match(rejected.error, /Play\(SystemChat\(TrailingBytes\)\)/);
    assert.doesNotMatch(rejected.error, /Do not publish|Old active action/);
    await until(() => broken.rejected, 'malformed client did not close the Direct socket');
    assert.equal(broken.raw.length, before, 'malformed chat emitted no extra packet');
    assert.equal(await page.evaluate(() => invalidActionObserved), false, 'malformed text was never submitted to the panel');
    assert.equal(await chat.count(), 0);
    assert.equal(await overlay.count(), 0);
    assert.equal(await canvas.getAttribute('data-fixture-render-active'), 'false');
  }
  const fresh = await open(paths[2], true);
  await until(async () => await chat.count() === 1 && await overlay.count() === 1, 'fresh chat panels not mounted');
  await hasLines([]);
  await assertClear();
  send(fresh, system(literal('Fresh session only')));
  await hasLines(['Fresh session only']);
  await fence(fresh);
  await moveAndClose(fresh);
  assert.equal(documents, 1, 'same page and canvas throughout');
  assert.equal(page.url(), origin + '/');
  assert.deepEqual(errors, []);
  console.log('Chromium Direct system chat renders only bounded literal text and overlays without wire replies or stale reconnect UI.');
} finally {
  await browser?.close();
  for (const socket of relay.clients) socket.terminate();
  await new Promise(resolve => relay.close(resolve));
  await new Promise(resolve => site.close(resolve));
}
