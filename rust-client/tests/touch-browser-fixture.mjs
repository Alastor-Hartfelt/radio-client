import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import http from 'node:http';
import { chromium, devices } from 'playwright';
import { WebSocketServer } from 'ws';
import { createTouchTerrainPeer, touchTerrainUsername } from './touch-terrain-peer.mjs';

const js = '/pkg/radio_rust_web.js';
const wasm = '/pkg/radio_rust_web_bg.wasm';
const server = http.createServer(async ({ url }, res) => {
  if (url === '/') {
    return res.writeHead(200, { 'Content-Type': 'text/html' }).end(
      '<!doctype html><meta name="viewport" content="width=device-width, initial-scale=1"><p id="status"></p>' +
      '<canvas id="game" tabindex="0" style="width:min(80vw,480px);height:180px;touch-action:none"></canvas>');
  }
  if (url !== js && url !== wasm) return res.writeHead(404).end();
  try {
    const data = await readFile(new URL('../site' + url, import.meta.url));
    res.writeHead(200, { 'Content-Type': url === js ? 'text/javascript' : 'application/wasm' }).end(data);
  } catch {
    res.writeHead(500).end();
  }
});
const wsServer = new WebSocketServer({ noServer: true, maxPayload: 4096 });
const sessions = new Map();
const errors = [];
server.on('upgrade', (req, socket, head) => {
  if (!['/touch-forward', '/touch-jump'].includes(req.url) ||
      req.headers.origin !== 'http://127.0.0.1:' + server.address().port) return socket.destroy();
  wsServer.handleUpgrade(req, socket, head, ws => wsServer.emit('connection', ws, req));
});
wsServer.on('connection', (socket, req) => {
  const peer = createTouchTerrainPeer({ send: bytes => socket.send(bytes),
    scenario: req.url === '/touch-jump' ? 'jump' : 'forward' });
  sessions.set(req.url, { peer, socket });
  socket.on('error', error => errors.push(error));
  socket.on('message', (bytes, binary) => {
    try { peer.receive(bytes, binary); }
    catch (error) { errors.push(error); socket.close(1002, 'invalid touch fixture packet'); }
  });
  socket.once('close', (code, reason) => {
    try { peer.observeClose(code, reason); }
    catch (error) { errors.push(error); }
  });
});
async function eventually(test) {
  const deadline = Date.now() + 4000;
  while (!test()) {
    assert.deepEqual(errors, []);
    if (Date.now() >= deadline) assert.fail('Touch fixture did not receive expected movement');
    await new Promise(resolve => setTimeout(resolve, 16));
  }
}

await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
const origin = 'http://127.0.0.1:' + server.address().port;
let browser;
try {
  browser = await chromium.launch({
    args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'],
  });
  const context = await browser.newContext(devices['Pixel 7 landscape']);
  const page = await context.newPage();
  const client = await context.newCDPSession(page);
  page.on('pageerror', error => errors.push(error));
  async function open(route) {
    await page.goto(origin);
    await page.evaluate(async ({ js, url, username }) => {
      const mod = await import(js);
      await mod.default();
      globalThis.touchResult = Promise.resolve(mod.probe_eagler_local_touch(url, username))
        .then(ok => ({ ok }), error => ({ error: String(error) }));
    }, { js, url: origin.replace(/^http/, 'ws') + route, username: touchTerrainUsername });
    await page.waitForFunction(() => document.querySelector('#game').dataset.grounded === 'true',
      null, { timeout: 4000 });
    const session = sessions.get(route);
    await eventually(() => session.peer.chunkAcks === 1 && session.peer.keepAliveReplies === 1);
    return session;
  }
  async function press(button) {
    await button.scrollIntoViewIfNeeded();
    const bounds = await button.boundingBox();
    assert.ok(bounds && bounds.width >= 40 && bounds.height >= 40, 'usable on-screen control target');
    await client.send('Input.dispatchTouchEvent', {
      type: 'touchStart',
      touchPoints: [{ x: bounds.x + bounds.width/2, y: bounds.y + bounds.height/2, id: 1 }],
    });
  }
  const end = () => client.send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
  async function close(session) {
    assert.deepEqual(errors, [], "peer rejected a touch packet before close");
    session.socket.close(1000, 'touch fixture complete');
    assert.deepEqual(await page.evaluate(() => globalThis.touchResult),
      { ok: 'Synthetic direct EaglerX interactive session completed' }, errors.map(error => error.message).join("; "));
    await eventually(() => session.peer.closed?.code === 1000);
  }

  assert.equal(await page.goto(origin).then(() => page.evaluate(() =>
    navigator.maxTouchPoints > 0 && /Android/.test(navigator.userAgent))), true);
  const forward = await open('/touch-forward');
  const forwardButton = page.getByRole('button', { name: /forward/i });
  await forwardButton.dispatchEvent('pointerdown', { pointerType: 'touch', pointerId: 12, button: 0 });
  await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  assert.deepEqual(errors, [], 'script pointer does not send unarmed movement');
  forward.peer.beginForward();
  await press(forwardButton);
  try {
    await eventually(() => forward.peer.forwardSamples.some(sample => sample.z < 11.25 && sample.z > 9.0));
    // Arm the peer before dispatch. One held pose can already be queued
    // ahead of the single terminal pose while Chromium handles touchEnd.
    // The peer still caps displacement and rejects motion after the quiet fence.
    forward.peer.releaseForward({ allowOneHeldPoseBeforeRelease: true });
  } finally {
    await end();
  }
  await page.evaluate(() => new Promise(resolve => {
    const positions = [];
    const collect = () => {
      positions.push(document.querySelector('#game').dataset.camera);
      if (positions.length < 16) requestAnimationFrame(collect);
      else resolve(positions.slice(-8));
    };
    requestAnimationFrame(collect);
  })).then(stable => assert.equal(new Set(stable).size, 1, 'camera stopped after a trusted finger release'));
  forward.peer.confirmStopped();
  await close(forward);

  const jump = await open('/touch-jump');
  jump.peer.beginJump();
  await press(page.getByRole('button', { name: /jump/i }));
  try { await eventually(() => jump.peer.jumpState === 'airborne'); }
  finally { await end(); }
  await eventually(() => jump.peer.jumpState === 'landed');
  assert.ok(jump.peer.peakY > 1.5);
  assert.equal(await page.locator('#game').getAttribute('data-grounded'), 'true');
  await close(jump);
  assert.deepEqual(errors, []);
  console.log('Android-emulated Chromium verified trusted finger press/hold/release, touch jump and landing; no physical device tested.');
} finally {
  await browser?.close();
  for (const client of wsServer.clients) client.terminate();
  await new Promise(resolve => wsServer.close(resolve));
  await new Promise(resolve => server.close(resolve));
}
