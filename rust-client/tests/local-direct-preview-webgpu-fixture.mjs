// Packaged Local Preview lifecycle; mocked WebGPU callbacks and actual WebGL2 fallback.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { createServer } from 'node:http';
import { createInterface } from 'node:readline';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';
import { WebSocketServer } from 'ws';
import { createDirectInteractivePeer } from './direct-interactive-peer.mjs';

const host = '127.0.0.1';
const upstream = createServer((_req, response) => response.writeHead(404).end());
const relay = new WebSocketServer({ noServer: true, maxPayload: 4096, perMessageDeflate: false });
const sessions = [];
let faults = 0, adapter, browser, exited, lines;
const watchdog = setTimeout(() => {
  adapter?.kill('SIGKILL');
  console.error('Synthetic Local Preview WebGPU lifecycle exceeded its bounded deadline.');
  process.exit(1);
}, 52_000);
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
      req.headers.authorization !== undefined || sessions.length >= 3 || sessions.some(s => !s.closed)) {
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
        return x >= 8.49 && x < 9.8 && Math.abs(y - 1) < 0.003 && z >= 9.29 && z <= 12.51 && onGround;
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
      } catch (error) {
        console.error('Local Preview peer rejected a frame:', error.message);
        faults++;
        ws.close(1002);
      }
    });
  });
});

async function until(predicate, ms, label = 'Expected bounded preview evidence not observed.') {
  const end = performance.now() + ms;
  do {
    assert.equal(faults, 0);
    if (await predicate()) return;
    await delay(25);
  } while (performance.now() < end);
  throw new Error(label);
}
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
  ] });

  const mockModule = `
    export async function makeWebGpuRenderer(canvas, initialMesh, reportFailure) {
      const seen = globalThis.radioGpuMock;
      ++seen.attempts;
      const mesh = initialMesh();
      if (!(mesh instanceof Float32Array) || mesh.length !== 0) throw Error('bad initial mesh');
      seen.candidate = canvas;
      seen.detached = !canvas.isConnected;
      await new Promise((resolve, reject) => {
        seen.release = () => seen.mode === 'reject' ? reject(Error('mock startup rejection')) : resolve();
      });
      let retired = false;
      seen.lose = () => reportFailure('mock device loss');
      return {
        replaceMesh(mesh) {
          if (retired || !(mesh instanceof Float32Array) || mesh.length % 27 ||
              !mesh.every(Number.isFinite)) throw Error('bad mutable triangle mesh');
          seen.triangleFloats = Math.max(seen.triangleFloats, mesh.length);
        },
        draw(uniforms, width, height) {
          if (retired || !(uniforms instanceof Float32Array) || uniforms.length !== 20 ||
              !uniforms.every(Number.isFinite) || width < 1 || height < 1) throw Error('bad frame');
          ++seen.draws;
        },
        dispose() { if (!retired) ++seen.disposals; retired = true; },
      };
    }`;
  const assets = new Set([url, ...['/local-preview.js', '/local-preview.css', '/webgpu.js',
    '/pkg/radio_rust_web.js', '/pkg/radio_rust_web_bg.wasm', '/favicon.ico'].map(path => origin + path)]);
  const sockets = [];
  async function open(mode) {
    const context = await browser.newContext({ serviceWorkers:'block', viewport:{ width:920, height:720 } });
    await context.addInitScript(mode => {
      Object.defineProperty(Navigator.prototype, 'gpu', { configurable:true, get:() => ({}) });
      globalThis.radioGpuMock = {mode, attempts:0, draws:0, triangleFloats:0, disposals:0};
    }, mode);
    const requested = [];
    await context.route('**/*', route => {
      const request = route.request();
      if (request.method() !== 'GET' || !assets.has(request.url())) { faults++; return route.abort(); }
      const path = new URL(request.url()).pathname;
      requested.push(path);
      if (path === '/webgpu.js') return route.fulfill({ status:200, contentType:'text/javascript', body:mockModule });
      return route.continue();
    });
    const page = await context.newPage();
    page.on('pageerror', err => { faults++; console.error(err); });
    page.on('websocket', socket => {
      if (socket.url() !== origin.replace(/^http:/,'ws:') + '/local-direct-preview') faults++;
      sockets.push(socket.url());
    });
    await page.goto(url);
    const state = page.locator('#local-preview-status');
    const join = page.locator('#local-preview-join');
    const leave = page.locator('#local-preview-leave');
    const canvas = page.locator('#game');
    await until(async () => await state.getAttribute('data-state') === 'idle' && await join.isEnabled(), 3500);
    await canvas.evaluate(node => { globalThis.originalPreviewCanvas = node; });
    const prior = sockets.length;
    await join.dispatchEvent('click');
    await join.evaluate(node => node.click());
    assert.equal(await state.getAttribute('data-state'), 'idle');
    assert.ok(!requested.some(path => path === '/webgpu.js' || path.startsWith('/pkg/')));
    assert.equal(sockets.length, prior);
    return {page, context, state, join, leave, canvas, requested};
  }
  const snapshot = () => ({ ...globalThis.radioGpuMock, candidate:undefined, release:undefined, lose:undefined });
  function checkSessions(n) {
    assert.equal(sockets.length, n);
    assert.equal(sessions.length, n);
    assert.equal(faults, 0);
  }
  async function holdStartup(t, prior) {
    await t.join.click();
    await until(() => t.page.evaluate(() => typeof radioGpuMock.release === 'function'), 6500, 'GPU boot never held');
    const seen = await t.page.evaluate(snapshot);
    assert.equal(seen.attempts, 1);
    assert.equal(seen.detached, true);
    assert.ok(await t.canvas.evaluate(node => node === originalPreviewCanvas));
    assert.equal(t.requested.filter(path => path === '/webgpu.js').length, 1);
    checkSessions(prior);
  }
  async function active(t, name, count) {
    await until(async () => await t.state.getAttribute('data-state') === 'active' &&
      await t.page.locator('#status').getAttribute('data-renderer') === name &&
      Number(await t.canvas.getAttribute('data-vertices')) > 0, 9000, 'Missing active terrain: '+name);
    checkSessions(count);
    await until(() => sessions[count-1].peer.chunkAcks === 1 && sessions[count-1].peer.keepAliveReplies === 1,
      2500, 'missing native-format batch and signed heartbeat acknowledgements');
  }
  async function leaveNormally(t, count) {
    await t.leave.click();
    await until(async () => sessions[count-1].closed && await t.state.getAttribute('data-state') === 'closed',
      6500, 'Trusted local Leave never closed.');
    checkSessions(count);
  }
  const cancelled = await open('hold');
  await holdStartup(cancelled, 0);
  await cancelled.leave.click();
  await cancelled.page.evaluate(() => radioGpuMock.release());
  await until(async () => await cancelled.state.getAttribute('data-state') === 'closed' &&
    (await cancelled.page.evaluate(snapshot)).disposals === 1, 6500, 'Canceled GPU candidate was retained.');
  assert.ok(await cancelled.canvas.evaluate(node => node === originalPreviewCanvas));
  assert.equal((await cancelled.page.evaluate(snapshot)).draws, 0);
  checkSessions(0);
  await cancelled.context.close();

  const refused = await open('reject');
  await holdStartup(refused, 0);
  await refused.page.evaluate(() => radioGpuMock.release());
  await active(refused, 'webgl2', 1);
  assert.equal((await refused.page.evaluate(snapshot)).draws, 0);
  await leaveNormally(refused, 1);
  await refused.context.close();

  const running = await open('accept');
  await holdStartup(running, 1);
  await running.page.evaluate(() => radioGpuMock.release());
  await active(running, 'webgpu', 2);
  assert.ok(await running.canvas.evaluate(node => node === radioGpuMock.candidate));
  const rendered = await running.page.evaluate(snapshot);
  assert.ok(rendered.triangleFloats > 0 && rendered.draws > 0,
    'Missing Rust triangle upload and first frame callback.');
  // Clean scenes intentionally skip duplicate draws. Cause fresh input instead
  // of requiring the renderer to waste frames while the player is stationary.
  await running.canvas.focus();
  await until(async () => await running.canvas.getAttribute('data-grounded') === 'true',
    2400, 'The preview never settled onto its Walk surface.');
  const motion = sessions[1].peer.movement.length;
  await running.page.keyboard.down('w');
  try {
    await until(async () => (await running.page.evaluate(snapshot)).draws > rendered.draws &&
      sessions[1].peer.movement.slice(motion).some(p => p.onGround && p.z < 12.4),
      2300, 'No new WebGPU callback after genuine grounded preview movement.');
  } finally { await running.page.keyboard.up('w'); }
  const inventory = running.page.locator('#local-preview-inventory');
  const notices = running.page.locator('#local-preview-notices');
  assert.equal(await inventory.isVisible(), true);
  const text = 'GPU mode still receives <b>literal</b> notices';
  const literal = Buffer.from(text, 'ascii');
  const equipment = Array.from({length:46}, (_, i) => i === 36 ? Buffer.from([1, 1, 0, 0]) : Buffer.alloc(1));
  sessions[1].peer.sendPlay(Buffer.concat([Buffer.from([0x79, 8, 0, literal.length]), literal, Buffer.alloc(1)]));
  sessions[1].peer.sendPlay(Buffer.concat([Buffer.from([0x12, 0, 1, 46]), ...equipment, Buffer.alloc(1)]));
  sessions[1].peer.sendPlay(Buffer.from([0x69, 0]));
  await inventory.locator(':scope > summary').click();
  await until(async () => await inventory.locator('#fixture-readonly-hotbar [data-slot="1"]').count() === 1 &&
    await inventory.locator('#fixture-readonly-hotbar [data-slot="1"]').textContent() === 'Slot 1: 1 item' &&
    await notices.locator('#fixture-system-chat > li').count() === 1 &&
    await notices.locator('#fixture-system-chat > li').textContent() === text,
    2800, 'GPU mode lost read-only authority surfaces');
  assert.equal(await notices.locator('b').count(), 0);
  assert.equal(await inventory.locator('#fixture-readonly-hotbar [data-slot="1"]').getAttribute('aria-current'), 'true');
  await running.page.evaluate(() => radioGpuMock.lose());
  await until(async () => sessions[1].closed && await running.state.getAttribute('data-state') === 'error',
    6500, 'Live loss never retired the session.');
  assert.equal(await running.page.locator('#local-preview-inventory').isVisible(), false);
  assert.equal((await running.page.evaluate(snapshot)).disposals, 1);
  checkSessions(2);
  assert.equal(await running.join.isDisabled(), true);
  await until(() => running.join.isEnabled(), 6500, 'Retry did not become available after cooldown');
  checkSessions(2);
  await running.join.dispatchEvent('click');
  await running.join.evaluate(node => node.click());
  checkSessions(2);
  await running.join.click();
  await active(running, 'webgl2', 3);
  assert.equal(await running.canvas.evaluate(node => node === radioGpuMock.candidate), false);
  await running.page.evaluate(() => radioGpuMock.lose()); // stale callback cannot retire fresh owner
  const heartbeat = sessions[2].peer.keepAliveReplies;
  sessions[2].peer.keepAlive();
  await until(() => sessions[2].peer.keepAliveReplies === heartbeat + 1, 2500, 'stale loss disturbed GL owner');
  assert.equal(await running.state.getAttribute('data-state'), 'active');
  assert.equal((await running.page.evaluate(snapshot)).attempts, 1);
  assert.equal(running.requested.filter(path => path === '/webgpu.js').length, 1);
  await leaveNormally(running, 3);
  await running.context.close();
  console.log('Packaged ordinary Local Preview: held MOCK WebGPU startup, cancellation without dial, rejection to WebGL2, live Rust callbacks, and trusted fresh WebGL2 after mock device loss.');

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
