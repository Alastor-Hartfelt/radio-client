// Packaged same-origin Local Preview; independent synthetic upstream, no real proxy.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { createServer } from 'node:http';
import { createInterface } from 'node:readline';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';
import { PNG } from 'pngjs';
import { WebSocketServer } from 'ws';
import { createDirectInteractivePeer } from './direct-interactive-peer.mjs';

const host = '127.0.0.1';
const touchMode = process.argv.includes('--readonly-touch');
const coarseWithoutTouch = process.argv.includes('--coarse-without-touch');
const touchWithoutCoarse = process.argv.includes('--touch-without-coarse');
// Opt-in: use the real helper and native provider on a host known to need
// WebGL2 fallback. This does not fake a rejected adapter or a renderer.
const stockFallback = process.argv.includes('--actual-webgpu-fallback');
assert.ok([touchMode, coarseWithoutTouch, touchWithoutCoarse, stockFallback].filter(Boolean).length <= 1);
const upstream = createServer((_req, response) => response.writeHead(404).end());
const relay = new WebSocketServer({ noServer: true, maxPayload: 4096, perMessageDeflate: false });
const sessions = [];
let faults = 0, adapter, browser, exited, lines;
const watchdog = setTimeout(() => {
  adapter?.kill('SIGKILL');
  console.error('Synthetic Local Preview exceeded its bounded deadline.');
  process.exit(1);
}, 40_000);
const quietName = Buffer.from('RadioFixture');
const standardName = Buffer.from('Radio');
function column() {
  const data = Buffer.alloc(2048);
  for (let z = 0; z < 16; z++) data.writeBigUInt64BE(0x1111111111111111n, z * 8);
  for (const y of [1, 2]) data.writeBigUInt64BE(0x222222n << 20n, (y * 16 + 8) * 8);
  const section = Buffer.concat([Buffer.from([1, 12, 0, 0, 4, 3, 0, 9, 1]), data, Buffer.alloc(2)]);
  return Buffer.concat([Buffer.from([0x2d]), Buffer.alloc(9),
    Buffer.from([128 | (section.length & 127), section.length >> 7]), section, Buffer.alloc(7)]);
}
upstream.on('upgrade', (req, socket, head) => {
  if (req.socket.remoteAddress !== host || req.headers.host !== `${host}:${upstream.address().port}` ||
      req.method !== 'GET' || req.url !== '/' || req.headers.cookie !== undefined ||
      req.headers.authorization !== undefined || sessions.length >= 2 || sessions.some(s => !s.closed)) {
    faults++;
    socket.destroy();
    return;
  }
  relay.handleUpgrade(req, socket, head, ws => {
    const record = { ws, closed: false };
    sessions.push(record);
    const peer = createDirectInteractivePeer({
      column,
      validateMovement({ x, y, z, onGround }) {
        return Math.abs(x - 8.5) < 0.003 && Math.abs(y - 1) < 0.003 && z >= 9.29 && z <= 12.5 && onGround;
      },
      send(bytes) {
        if (peer.trace.length === 2 && bytes[0] === 5) {
          bytes = Buffer.concat([Buffer.from([5, quietName.length]), quietName, bytes.subarray(7)]);
        } else if (bytes[0] === 0x48) {
          bytes = Buffer.from(bytes);
          bytes.writeDoubleBE(8.5, 3);
          bytes.writeDoubleBE(12.5, 19);
        }
        ws.send(bytes);
      },
    });
    record.peer = peer;
    ws.on('error', () => { faults++; });
    ws.once('close', () => { record.closed = true; });
    ws.on('message', (bytes, binary) => {
      try {
        assert.ok(binary && bytes.length);
        const n = peer.trace.length;
        if (n === 0) {
          assert.ok(bytes.subarray(-quietName.length - 2).equals(
            Buffer.concat([Buffer.from([0, quietName.length]), quietName])));
          bytes = Buffer.concat([bytes.subarray(0, -quietName.length - 1), Buffer.from([standardName.length]), standardName]);
        } else if (n === 1) {
          assert.ok(bytes.equals(Buffer.concat([Buffer.from([4, quietName.length]), quietName, Buffer.alloc(6)])));
          bytes = Buffer.concat([Buffer.from([4, standardName.length]), standardName, Buffer.alloc(6)]);
        } else if (n === 8 && bytes[0] === 0x1f) {
          assert.equal(bytes.length, 34);
          assert.deepEqual([1, 9, 17].map(offset => bytes.readDoubleBE(offset)), [8.5, 1, 12.5]);
          bytes = Buffer.from(bytes);
          bytes.writeDoubleBE(8, 1);
          bytes.writeDoubleBE(12, 17);
        }
        peer.receive(bytes, binary); // Exact startup, ACKs, signed keepalive, or valid motion only.
      } catch {
        faults++;
        ws.close(1002);
      }
    });
  });
});

async function until(predicate, ms) {
  const end = performance.now() + ms;
  do {
    assert.equal(faults, 0);
    if (await predicate()) return;
    await delay(25);
  } while (performance.now() < end);
  throw new Error('Expected bounded preview evidence not observed.');
}
const pixelProof = async canvas => {
  const image = PNG.sync.read(await canvas.screenshot({ timeout: 2300 }));
  const rgb = new Set();
  let green = 0, sky = 0;
  for (let i = 0; i < image.data.length; i += 4) {
    const [r, g, b] = [image.data[i], image.data[i + 1], image.data[i + 2]];
    rgb.add(image.data.readUInt32BE(i) >>> 8);
    if (g > r + 12 && g > b + 12) green++;
    if (b > r + 30 && b > g + 10) sky++;
  }
  return rgb.size >= 4 && green > 500 && sky > 500;
};

try {
  upstream.listen(0, host);
  await once(upstream, 'listening');
  adapter = spawn(process.execPath, [fileURLToPath(new URL('./serve-local-direct-preview.mjs', import.meta.url)),
    '--authorize-disposable-preview', `--proxy-port=${upstream.address().port}`], { stdio: ['ignore', 'pipe', 'ignore'] });
  exited = Promise.race([once(adapter, 'exit'), once(adapter, 'error')]).then(() => true, () => true);
  lines = createInterface({ input: adapter.stdout });
  const startup = new AbortController();
  let url;
  try {
    url = await Promise.race([
      once(lines, 'line').then(([line]) => line),
      exited.then(() => { throw new Error('Local preview adapter exited before readiness.'); }),
      delay(4000, null, { signal: startup.signal }).then(() => { throw new Error('Local preview adapter did not start.'); }),
    ]);
  } finally {
    startup.abort();
    lines.close();
    adapter.stdout.resume();
  }
  assert.match(url, /^http:\/\/127\.0\.0\.1:[1-9][0-9]{0,4}\/local-preview\.html$/);
  const origin = new URL(url).origin;
  const wsUrl = `${origin.replace('http:', 'ws:')}/local-direct-preview`;
  browser = await chromium.launch({ timeout: 6500, args: [
    `--proxy-server=${origin}`, '--proxy-bypass-list=<-loopback>;127.0.0.1',
    '--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1',
    '--disable-background-networking', '--disable-component-update', '--disable-quic',
    '--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist',
    ...(stockFallback ? ['--enable-unsafe-webgpu', '--use-webgpu-adapter=swiftshader'] : []),
  ] });
  const allowed = new Set([url, ...['/local-preview.js', '/local-preview.css', '/pkg/radio_rust_web.js',
    '/pkg/radio_rust_web_bg.wasm', '/favicon.ico'].map(path => origin + path)]);
  const gpuHelper = origin + '/webgpu.js';
  let gpuHelperRequests = 0;
  if (stockFallback) allowed.add(gpuHelper);
  async function restrictedPage(options) {
    const page = await browser.newPage({ serviceWorkers: 'block', ...options });
    if (!stockFallback) {
      // Run the established pixel and touch proofs on the intended backend.
      await page.addInitScript(() => Object.defineProperty(navigator, 'gpu', {value: undefined}));
    } else {
      await page.addInitScript(() => {
        const gpu = navigator.gpu;
        if (!gpu) return;
        const facts = {adapterRequests:0, canvasAttempts:0, sockets:[]};
        globalThis.stockFallbackFacts = facts;
        const requestAdapter = gpu.requestAdapter;
        Object.defineProperty(gpu, 'requestAdapter', {value:function(...args) {
          ++facts.adapterRequests;
          return Reflect.apply(requestAdapter, this, args);
        }});
        const getContext = HTMLCanvasElement.prototype.getContext;
        HTMLCanvasElement.prototype.getContext = function(kind, ...args) {
          if (kind === 'webgpu') ++facts.canvasAttempts;
          return Reflect.apply(getContext, this, [kind, ...args]);
        };
        globalThis.WebSocket = new Proxy(WebSocket, {construct(target, args, newTarget) {
          facts.sockets.push({url:String(args[0]), adapterRequests:facts.adapterRequests});
          return Reflect.construct(target, args, newTarget);
        }});
      });
    }
    await page.route('**/*', route => {
      if (route.request().method() === 'GET' && allowed.has(route.request().url())) {
        if (route.request().url() === gpuHelper) ++gpuHelperRequests;
        return route.continue();
      }
      faults++;
      return route.abort();
    });
    page.on('pageerror', () => { faults++; });
    return page;
  }
  const page = await restrictedPage(touchMode || coarseWithoutTouch ?
    { viewport: { width: 390, height: 760 }, screen: { width: 390, height: 760 }, isMobile: true, hasTouch: true } :
    { viewport: { width: 1100, height: 760 } });
  const cdp = touchMode ? await page.context().newCDPSession(page) : null;
  if (coarseWithoutTouch || touchWithoutCoarse) {
    await page.addInitScript(points => {
      Object.defineProperty(Navigator.prototype, 'maxTouchPoints', { configurable: true, get: () => points });
    }, coarseWithoutTouch ? 0 : 2);
  }
  let sockets = 0;
  page.on('websocket', ws => {
    if (ws.url() !== wsUrl) faults++;
    sockets++;
  });
  await page.goto(url);
  if (coarseWithoutTouch || touchWithoutCoarse) {
    assert.deepEqual(await page.evaluate(() => ({
      points: navigator.maxTouchPoints, coarse: matchMedia('(any-pointer: coarse)').matches,
    })), { points: coarseWithoutTouch ? 0 : 2, coarse: coarseWithoutTouch });
  }
  const join = page.locator('#local-preview-join'), leave = page.locator('#local-preview-leave');
  const status = page.locator('#local-preview-status'), canvas = page.locator('#game');
  const settle = (selector, timeout) => page.locator(selector).waitFor({ state: 'attached', timeout });
  assert.equal(await status.getAttribute('data-state'), 'idle');
  assert.equal(await page.locator('#local-preview-touch').isVisible(), false);
  await join.dispatchEvent('click');
  await delay(125);
  assert.equal(sockets, 0);
  assert.equal(sessions.length, 0);
  assert.equal(await status.getAttribute('data-state'), 'idle');
  assert.equal(gpuHelperRequests, 0, 'GPU setup must wait for a trusted Join');
  if (stockFallback) {
    assert.ok(await page.evaluate(() => navigator.gpu && isSecureContext));
    assert.deepEqual(await page.evaluate(() => stockFallbackFacts), {
      adapterRequests:0, canvasAttempts:0, sockets:[],
    });
  }
  async function joinVisible(expected) {
    if (touchMode) await join.tap();
    else await join.click();
    try {
      await settle('#local-preview-status[data-state=active]', 8500);
    } catch (error) {
      if (stockFallback) console.error('Stock fallback observations:', {
        expected, sockets, upstreamSessions:sessions.length, gpuHelperRequests,
        state:await status.getAttribute('data-state'), message:await status.innerText(),
        renderer:await page.locator('#status').getAttribute('data-renderer'),
        facts:await page.evaluate(() => stockFallbackFacts),
      });
      throw error;
    }
    assert.equal(sockets, expected);
    assert.equal(sessions.length, expected);
    assert.equal(await page.locator('#status').getAttribute('data-renderer'), 'webgl2');
    const ignored=await page.evaluate(async()=>{
      const wasm=await import('/pkg/radio_rust_web.js');
      return wasm.stop_demo();
    });
    assert.equal(ignored,false,'offline fallback cannot retire a live Rust-owned preview');
    assert.equal(await status.getAttribute('data-state'),'active');
    assert.match(await status.innerText(), /WebGL2/);
    assert.ok(Number(await canvas.getAttribute('data-vertices')) > 0);
    if (stockFallback) {
      const facts = await page.evaluate(() => stockFallbackFacts);
      assert.equal(facts.adapterRequests, 1, 'probe the real adapter once before entering failed-provider fallback');
      assert.ok(facts.canvasAttempts >= 1, 'exercise a real GPU canvas context attempt');
      assert.deepEqual(facts.sockets, Array.from({length: expected}, () => ({
        url:wsUrl, adapterRequests:1,
      })), 'only one owned socket per trusted Join after the provider decision');
      assert.equal(gpuHelperRequests, 1, 'use the actual packaged module without substituting route responses');
    }
    if (!touchMode) await until(() => pixelProof(canvas), 3500);
  }
  await joinVisible(1);
  await canvas.focus();
  await settle('#game[data-grounded=true]', 2500);
  const moveToWall = async () => {
    await settle('#game[data-collision=blocked]', 5000);
    await until(() => sessions[0].peer.movement.filter(pose => pose.z < 12).length >= 2 &&
      sessions[0].peer.movement.some(pose => pose.onGround && pose.collided), 1200);
  };
  const panel = page.locator('#fixture-touch-controls[data-mode="readonly-preview"]');
  if (touchMode) {
    assert.equal(await panel.locator('button').count(), 5);
    assert.deepEqual(await panel.locator('.fixture-dpad button').allTextContents(), ['▲', '▼', '◀', '▶']);
    assert.equal(await panel.getByRole('button', {name:'Jump', exact:true}).count(), 1);
    assert.match(await page.locator('#local-preview-controls').innerText(), /touch pad/);
    const forward = panel.getByRole('button', { name: 'Hold to move forward' });
    for (const control of await panel.getByRole('button').all()) {
      const box = await control.boundingBox();
      assert.ok(box && box.width >= 44 && box.height >= 44);
    }
    await forward.scrollIntoViewIfNeeded();
    const box = await forward.boundingBox();
    const point = { x: Math.round(box.x + box.width / 2), y: Math.round(box.y + box.height / 2), id: 1 };
    assert.ok(point.x > 0 && point.x < 390 && point.y > 0 && point.y < 760);
    assert.equal(await forward.evaluate((node, {x, y}) => node.contains(document.elementFromPoint(x, y)), point), true);
    const touch = (type, at) => cdp.send('Input.dispatchTouchEvent', { type, touchPoints: at ? [at] : [] });
    const motions = () => sessions[0].peer.movement.filter(p => p.z < 12.49);
    await forward.dispatchEvent('pointerdown', { pointerType: 'touch', pointerId: 1, button: 0,
      clientX: point.x, clientY: point.y });
    await delay(180);
    assert.equal(await forward.getAttribute('data-held'), 'false');
    assert.equal(motions().length, 0);
    await touch('touchStart', point);
    await settle('#fixture-touch-forward[data-held=true]', 1000);
    await until(() => motions().length >= 1, 1300);
    await touch('touchCancel');
    await settle('#fixture-touch-forward[data-held=false]', 1000);
    await delay(130);
    const cancelledAt = motions().at(-1).z;
    assert.ok(cancelledAt > 9.6 && cancelledAt < 12.49);
    await delay(220);
    assert.equal(motions().at(-1).z, cancelledAt);

    await touch('touchStart', point);
    await until(() => motions().at(-1).z < cancelledAt, 1300);
    await leave.focus();
    await settle('#fixture-touch-forward[data-held=false]', 1000);
    await settle('#game[data-touch-active=false]', 1000);
    await touch('touchEnd');
    await canvas.focus();
    await forward.scrollIntoViewIfNeeded();
    await delay(120);
    const unfocusedAt = motions().at(-1).z;
    assert.ok(unfocusedAt > 9.6);
    await delay(220);
    assert.equal(motions().at(-1).z, unfocusedAt);
    await touch('touchStart', point);
    try { await moveToWall(); }
    finally { await touch('touchEnd'); }
    await settle('#fixture-touch-forward[data-held=false]', 1000);
  } else {
    assert.equal(await panel.count(), 0);
    await page.keyboard.down('w');
    try { await moveToWall(); }
    finally { await page.keyboard.up('w'); }
  }
  await leave.dispatchEvent('click');
  assert.equal(await status.getAttribute('data-state'), 'active');
  if (touchMode) await leave.tap();
  else await leave.click();
  await settle('#local-preview-status[data-state=closed]', 6500);
  assert.match(await status.innerText(), /You left the local preview/);
  assert.equal(await status.getAttribute('data-can-join'), 'false');
  await until(() => sessions[0].closed, 2500);
  assert.equal(await panel.count(), 0);
  await settle('#local-preview-status[data-can-join=true]', 6500);
  assert.equal(sockets, 1);
  assert.equal(sessions.length, 1);

  await joinVisible(2);
  assert.equal(await canvas.getAttribute('data-collision'), 'clear');
  if (touchMode) {
    await settle('#game[data-grounded=true]', 2500);
    await delay(150);
    assert.equal(sessions[1].peer.movement.filter(p => p.z < 12.49).length, 0);
    assert.equal(await panel.locator('[data-held=true]').count(), 0);
  }
  sessions[1].ws.close(1011, 'synthetic error');
  await settle('#local-preview-status[data-state=error]', 6500);
  assert.match(await status.innerText(), /disconnected unexpectedly/);
  assert.equal(await panel.count(), 0);
  assert.equal(await page.locator('#local-preview-touch').isVisible(), false);
  assert.doesNotMatch(await page.locator('#local-preview-controls').innerText(), /touch pad/);
  await until(() => sessions[1].closed, 2500);
  assert.equal(sockets, 2);
  assert.equal(sessions.length, 2);

  const phone = await restrictedPage({ viewport: { width: 390, height: 720 }, isMobile: true, hasTouch: true });
  phone.on('websocket', () => { faults++; });
  await phone.goto(url);
  for (const id of ['#local-preview-join', '#local-preview-status']) {
    const node = phone.locator(id);
    assert.ok(await node.isVisible());
    const box = await node.boundingBox();
    assert.ok(box && box.x >= 0 && box.y >= 0 && box.x + box.width <= 391 && box.y + box.height <= 720);
  }
  assert.equal(faults, 0);
  if (coarseWithoutTouch || touchWithoutCoarse)
    console.log('Local Preview: one-sided touch capability does not mount touch controls and preserves manual lifecycle.');
  if (touchMode) console.log('Mobile-emulated Local Preview: four direction controls, trusted touch, cancel, wall, fresh session and no gameplay writes.');
  if (stockFallback) {
    const facts = await page.evaluate(() => stockFallbackFacts);
    console.log(`Stock WebGPU preflight: ${facts.adapterRequests} native adapter requests, ${facts.canvasAttempts} native context requests, verification continued only on actual WebGL2.`);
  }
  console.log('Synthetic Local Preview: trusted joins, actual WebGL2 and grounded wall, local Leave, distinct upstream error, no automatic dial.');
} finally {
  try {
    await browser?.close();
  } finally {
    if (adapter && adapter.exitCode === null && adapter.signalCode === null) {
      adapter.kill('SIGTERM');
      const wait = new AbortController();
      try {
        const stopped = await Promise.race([exited, delay(2000, false, { signal: wait.signal })]);
        if (!stopped) {
          adapter.kill('SIGKILL');
          await Promise.race([exited, delay(1000, false, { signal: wait.signal })]);
        }
      } finally { wait.abort(); }
    }
    for (const ws of relay.clients) ws.terminate();
    await new Promise(resolve => relay.close(resolve));
    if (upstream.listening) {
      upstream.closeAllConnections();
      await new Promise(resolve => upstream.close(resolve));
    }
    clearTimeout(watchdog);
  }
}
