// Exercise the packaged entry point, not an injected page or probe invocation.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { setTimeout as delay } from 'node:timers/promises';
import { chromium } from 'playwright';
import { PNG } from 'pngjs';
import { WebSocketServer } from 'ws';
import { createDirectInteractivePeer, expectedDirectInteractiveTrace } from './direct-interactive-peer.mjs';

const host = '127.0.0.1';
const rendererModes = process.argv.slice(2);
assert.ok(rendererModes.length <= 1 && rendererModes.every(mode =>
  ['--webgpu', '--webgpu-mock', '--webgpu-rejected', '--require-real-webgpu'].includes(mode)), 'invalid renderer witness mode');
const mode = rendererModes[0] ?? 'no-gpu';
const requireRealGpu = mode === '--require-real-webgpu';
const realGpu = requireRealGpu || mode === '--webgpu';
const mockGpu = mode === '--webgpu-mock' || mode === '--webgpu-rejected';
const mockReject = mode === '--webgpu-rejected';
const injectedGpuModule = `
export async function makeWebGpuRenderer(_canvas, initialMesh, reportFailure) {
  const hooks = globalThis.localGpuFixture;
  ++hooks.attempts;
  const initial = initialMesh();
  if (!(initial instanceof Float32Array) || initial.length !== 0)
    throw new Error('invalid local WebGPU bootstrap mesh');
  await new Promise((resolve, reject) => {
    hooks.releaseBoot = () => hooks.reject ? reject(new Error('fixture startup rejection')) : resolve();
  });
  let retired = false;
  hooks.lose = () => reportFailure('fixture renderer lost');
  return {
    replaceMesh(mesh) {
      if (retired || !(mesh instanceof Float32Array) || mesh.length % 27 !== 0 ||
          !mesh.every(Number.isFinite)) throw new Error('invalid combined triangle upload');
      hooks.vertices = Math.max(hooks.vertices, mesh.length);
    },
    draw(uniforms, width, height) {
      if (retired || !(uniforms instanceof Float32Array) || uniforms.length !== 20 ||
          !uniforms.every(Number.isFinite) || width < 1 || height < 1) throw new Error('invalid combined draw');
      ++hooks.draws;
    },
    dispose() {
      if (!retired) ++hooks.disposals;
      retired = true;
    },
  };
}`;
const html = '/local-play.html';
const socketPath = '/local-direct-play';
const mime = new Map([
  [html, 'text/html'],
  ['/local-play.js', 'text/javascript'],
  ['/webgpu.js', 'text/javascript'],
  ['/pkg/radio_rust_web.js', 'text/javascript'],
  ['/pkg/radio_rust_web_bg.wasm', 'application/wasm'],
]);
const requests = [];
const failures = [];
const sessions = [];
let canonicalDocuments = 0;
const site = createServer(async ({ url }, reply) => {
  const { pathname, search } = new URL(url, 'http://127.0.0.1');
  if (!mime.has(pathname)) return reply.writeHead(404).end();
  requests.push(pathname);
  if (pathname === html && !search) ++canonicalDocuments;
  try {
    const bytes = await readFile(new URL('../site' + pathname, import.meta.url));
    reply.writeHead(200, { 'Content-Type': mime.get(pathname) }).end(bytes);
  } catch { reply.writeHead(500).end(); }
});
const relay = new WebSocketServer({ noServer: true, maxPayload: 4096 });
site.on('upgrade', (request, socket, head) => {
  if (request.url !== socketPath || request.headers.origin !== origin ||
      sessions.length >= 5 || sessions.some(entry => entry.socket.readyState !== 3)) {
    failures.push('unexpected socket route, origin, or concurrent join');
    return socket.destroy();
  }
  relay.handleUpgrade(request, socket, head, ws => relay.emit('connection', ws));
});
relay.on('connection', socket => {
  const peer = createDirectInteractivePeer({ send: bytes => socket.send(bytes) });
  const raw = [];
  const entry = { peer, socket, raw, transportClosed: false, expectedLoss: false };
  sessions.push(entry);
  socket.on('error', error => failures.push(error.message));
  socket.on('message', (bytes, binary) => {
    try {
      assert.ok(raw.length < 100, 'excess serverbound data');
      raw.push(Buffer.from(bytes));
      peer.receive(bytes, binary); // No chat, input, selection, inventory or block-action extension.
    } catch (error) { failures.push(error.message); socket.close(1002, 'unexpected combined fixture packet'); }
  });
  socket.once('close', (code, reason) => {
    entry.transportClosed = true;
    if (entry.expectedLoss) return;
    try { peer.observeClose(code, reason); }
    catch (error) { failures.push(error.message); }
  });
});

function literal(packet, text, suffix = []) {
  const bytes = Buffer.from(text, 'ascii');
  const len = Buffer.alloc(2);
  len.writeUInt16BE(bytes.length);
  return Buffer.concat([Buffer.from([packet, 8]), len, bytes, Buffer.from(suffix)]);
}
function inventory(count) {
  const slots = Array.from({ length: 46 }, (_, index) =>
    index === 36 ? Buffer.from([count, 1, 0, 0]) : Buffer.from([0]));
  return Buffer.concat([Buffer.from([0x12, 0, 1, 46]), ...slots, Buffer.from([0])]);
}
async function until(check, label) {
  const end = performance.now() + 5000;
  do {
    assert.deepEqual(failures, [], label);
    if (await check()) return;
    await delay(12);
  } while (performance.now() < end);
  assert.deepEqual(failures, [], label);
  assert.fail(label);
}

await new Promise((resolve, reject) => { site.once('error', reject); site.listen(0, host, resolve); });
const origin = `http://${host}:${site.address().port}`;
const endpoint = origin.replace(/^http:/, 'ws:') + socketPath;
let browser;
try {
  browser = await chromium.launch({
    args: requireRealGpu
      // Let Chromium use the local device/driver instead of forcing the CI software adapter.
      ? ['--enable-unsafe-webgpu', '--ignore-gpu-blocklist']
      : ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist',
        ...(realGpu ? ['--enable-unsafe-webgpu', '--use-webgpu-adapter=swiftshader'] : [])],
  });
  const context = await browser.newContext({ viewport: { width: 1060, height: 850 } });
  if (!realGpu) await context.addInitScript(({ mockGpu, mockReject }) => {
    Object.defineProperty(navigator, 'gpu', { value: mockGpu ? Object.freeze({}) : undefined });
    if (mockGpu) globalThis.localGpuFixture = {
      attempts: 0, draws: 0, vertices: 0, disposals: 0, reject: mockReject,
    };
  }, { mockGpu, mockReject });
  if (realGpu) await context.addInitScript(() => {
    if (!globalThis.GPUAdapter) return;
    const native = GPUAdapter.prototype.requestDevice;
    GPUAdapter.prototype.requestDevice = async function(...args) {
      const device = await native.apply(this, args);
      globalThis.localFixtureRealDevice = device;
      return device;
    };
  });
  const sockets = [];
  const blockedHost = origin.replace('127.0.0.1', 'localhost');
  // Never allow an unstable route or externally influenced URL to dial, even
  // if routing regresses. Pass through only this exact synthetic peer.
  await context.routeWebSocket('**/*', route => {
    sockets.push(route.url());
    if (route.url() === endpoint) route.connectToServer();
    else { failures.push('unexpected non-fixture WebSocket'); route.close(); }
  });
  await context.route('**/*', route => {
    const url = new URL(route.request().url());
    if (mockGpu && url.origin === origin && url.pathname === '/webgpu.js')
      return route.fulfill({ contentType: 'text/javascript', body: injectedGpuModule });
    if ((url.origin === origin && mime.has(url.pathname)) ||
      (url.origin === blockedHost && [html, '/local-play.js'].includes(url.pathname))) return route.continue();
    failures.push('unexpected non-fixture resource');
    return route.abort();
  });

  for (const address of [
    origin + html + '?server=ws%3A%2F%2F192.0.2.1%3A9&name=NotRadio',
    origin + html + '#other',
    blockedHost + html,
  ]) {
    const blocked = await context.newPage();
    blocked.on('pageerror', error => failures.push(error.message));
    await blocked.goto(address);
    await until(async () => await blocked.locator('#local-session-status').getAttribute('data-state') === 'blocked',
      'noncanonical page was not blocked');
    assert.equal(await blocked.locator('#local-join').isDisabled(), true);
    await blocked.locator('#local-join').dispatchEvent('click');
    assert.equal(requests.some(resource => resource.startsWith('/pkg/')), false);
    assert.deepEqual(sockets, []);
    await blocked.close();
  }
  let gpuRenderable = false;
  if (realGpu) {
    // Driver availability requires the actual helper pipeline and actual queue
    // submission, not just requestAdapter()/requestDevice() succeeding.
    const preflight = await context.newPage();
    await preflight.goto(origin + html + '?gpu-calibration');
    const facts = await preflight.evaluate(async () => {
      let failure = '';
      let renderer;
      try {
        const { makeWebGpuRenderer } = await import('/webgpu.js');
        const canvas = document.createElement('canvas');
        renderer = await makeWebGpuRenderer(canvas, () => new Float32Array(), reason => { failure = reason; });
        const mesh = new Float32Array([
          -1, -1, 1, 0, 1, 0, 1, 0, 0, 1, -1, 1, 0, 1, 0, 0, 1, 0, 0, 1, 1, 0, 1, 0, 0, 0, 1,
        ]);
        renderer.replaceMesh(mesh);
        renderer.draw(new Float32Array([1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 1, 1, .5, 0]), 240, 160);
        await globalThis.localFixtureRealDevice.queue.onSubmittedWorkDone();
        return { renderable: !failure, reason: failure };
      } catch (error) { return { renderable: false, reason: String(error) }; }
      finally { renderer?.dispose(); }
    });
    gpuRenderable = facts.renderable;
    console.log('Actual Chromium WebGPU pipeline/submission:', facts);
    await preflight.close();
    assert.deepEqual(sockets, [], 'GPU calibration must not dial');
    if (requireRealGpu) assert.equal(gpuRenderable, true, `actual WebGPU pipeline unavailable: ${facts.reason}`);
  }
  const beforeCanonical = canonicalDocuments;
  const gpuRequestsBeforeJoin = requests.filter(url => url === '/webgpu.js').length;
  const expectsGpu = (realGpu && gpuRenderable) || (mockGpu && !mockReject);
  const page = await context.newPage();
  page.on('pageerror', error => failures.push(error.message));
  await page.goto(origin + html);
  const join = page.locator('#local-join');
  const state = page.locator('#local-session-status');
  const canvas = page.locator('#game');
  const chat = page.locator('#fixture-system-chat > li');
  const action = page.locator('#fixture-action-bar');
  const readonly = page.locator('#fixture-readonly-inventory');
  const hotbar = page.locator('#fixture-readonly-hotbar');
  const firstSlot = hotbar.locator('.fixture-readonly-hotbar-slot[data-slot="1"]');
  await until(async () => await state.getAttribute('data-state') === 'idle' && await join.isEnabled(), 'canonical packaged Join never became ready');
  await canvas.evaluate(element => { globalThis.originalCombinedCanvas = element; });
  await join.dispatchEvent('click');
  await join.evaluate(button => button.click());
  assert.equal(await state.getAttribute('data-state'), 'idle');
  assert.equal(requests.some(resource => resource.startsWith('/pkg/')), false, 'no WASM download before a trusted Join');
  assert.deepEqual(sockets, [], 'no socket before a trusted Join');

  async function begin(index, renderer) {
    const old = page.locator('#game');
    await old.evaluate(element => { globalThis.previousCombinedCanvas = element; });
    await join.click();
    if (index === 0 && mockGpu) {
      await until(async () => await state.getAttribute('data-state') === 'connecting' &&
        await page.evaluate(() => typeof localGpuFixture.releaseBoot === 'function'),
      'trusted join did not enter controlled GPU startup');
      assert.deepEqual(sockets, [], 'GPU preflight must settle before the first socket dial');
      assert.equal(await canvas.evaluate(element => originalCombinedCanvas === element), true,
        'pending detached preflight cannot claim the live canvas');
      await page.evaluate(() => localGpuFixture.releaseBoot());
    }
    await until(async () => sessions[index]?.peer.keepAliveReplies === 1 &&
      await state.getAttribute('data-state') === 'active' &&
      await canvas.getAttribute('data-fixture-render-active') === 'true', 'trusted Join did not reach continuous Play');
    assert.equal(await join.isDisabled(), true);
    assert.equal(await state.getAttribute('data-renderer'), renderer);
    if (renderer === 'webgl2') assert.equal(await state.getAttribute('data-renderer-fallback'), 'true');
    const same = await canvas.evaluate(element => previousCombinedCanvas === element);
    assert.equal(same, !expectsGpu, 'GPU attach or explicit retry after GPU loss requires a separate canvas');
    if (mode === 'no-gpu') {
      assert.equal(await canvas.evaluate(element => originalCombinedCanvas === element), true);
      assert.equal(requests.includes('/webgpu.js'), false, 'no GPU helper fetched on unavailable navigator.gpu');
    }
    const entry = sessions[index];
    assert.deepEqual(entry.peer.trace, expectedDirectInteractiveTrace(), 'exact Radio v5/776 handshake and spawn echo');
    assert.equal(entry.peer.chunkAcks, 1);
    assert.deepEqual(await chat.allTextContents(), [], 'new session inherits no old chat');
    assert.equal(await action.isHidden(), true);
    assert.ok(await firstSlot.count() === 0 || !(await firstSlot.textContent()).includes('items'),
      'new session inherits no old occupied hotbar');
    return entry;
  }

  async function fence(entry) {
    const replies = entry.peer.keepAliveReplies;
    const before = entry.raw.length;
    entry.peer.keepAlive();
    await until(() => entry.peer.keepAliveReplies === replies + 1, 'exact Play heartbeat was not echoed');
    assert.deepEqual(entry.raw.slice(before).map(bytes => bytes[0]), [0x1c], 'only the expected liveness reply may follow non-motion input');
  }

  async function visibleTerrain() {
    await until(async () => {
      const pixels = PNG.sync.read(await canvas.screenshot({ timeout: 3500 }));
      let grass = 0;
      let sky = 0;
      for (let i = 0; i < pixels.data.length; i += 4) {
        const { data } = pixels;
        if (data[i + 1] > data[i] + 15 && data[i + 1] > data[i + 2] + 10) ++grass;
        if (data[i + 2] > data[i] + 24 && data[i + 2] > data[i + 1] + 10) ++sky;
      }
      return grass > 500 && sky > 500;
    }, 'packaged canvas did not show actual terrain and sky pixels');
  }

  async function finish(entry, complete) {
    entry.socket.close(1000, 'combined synthetic fixture complete');
    await until(async () => entry.peer.closed?.code === 1000 &&
      await state.getAttribute('data-state') === (complete ? 'closed' : 'error') &&
      await join.isEnabled(), 'combined page did not distinguish clean completed vs incomplete evidence');
    if (complete) {
      assert.match(await state.textContent(), /complete/i);
    } else {
      assert.doesNotMatch(await state.textContent(), /combined local play completed/i);
    }
    assert.equal(await page.locator('#fixture-system-chat').count(), 0);
    assert.equal(await action.count(), 0);
    assert.equal(await readonly.count(), 0);
    assert.equal(await canvas.getAttribute('data-fixture-render-active'), 'false');
  }

  async function loseRenderer(entry) {
    entry.expectedLoss = true;
    const count = sockets.length;
    await page.evaluate(real => {
      if (real) return localFixtureRealDevice.destroy();
      return localGpuFixture.lose();
    }, realGpu);
    await until(async () => entry.transportClosed && await state.getAttribute('data-state') === 'error' &&
      await join.isEnabled() && await canvas.getAttribute('data-fixture-render-active') === 'false', 'renderer loss did not abort the owning local socket');
    const ticked = await page.evaluate(() => new Promise(resolve => {
      let frame;
      let remaining = 8;
      const timer = setTimeout(() => { cancelAnimationFrame(frame); resolve(false); }, 2500);
      const tick = () => {
        if (--remaining === 0) { clearTimeout(timer); resolve(true); }
        else frame = requestAnimationFrame(tick);
      };
      frame = requestAnimationFrame(tick);
    }));
    assert.ok(ticked);
    assert.equal(sockets.length, count, 'device loss must not auto-dial another socket');
    assert.equal(await readonly.count(), 0);
    assert.equal(await action.count(), 0);
    assert.equal(await page.locator('#fixture-system-chat').count(), 0);
    await join.evaluate(button => button.click());
    assert.equal(sockets.length, count, 'script-triggered recovery cannot dial');
    if (mockGpu) assert.deepEqual(await page.evaluate(() => [localGpuFixture.attempts, localGpuFixture.disposals]), [1, 1]);
  }

  const full = { chat: true, inventory: true, move: true, complete: true };
  const profiles = mode === 'no-gpu' ? [
    full,
    { chat: true, inventory: false, move: true, complete: false },
    { chat: false, inventory: true, move: true, complete: false },
    { chat: true, inventory: true, move: false, complete: false },
    full,
  ] : expectsGpu ? [{ ...full, loss: true }, full] : [full];
  for (const [index, profile] of profiles.entries()) {
    const renderer = index === 0 && expectsGpu ? 'webgpu' : 'webgl2';
    const entry = await begin(index, renderer);
    if (mockGpu && renderer === 'webgpu') {
      await until(() => page.evaluate(() => localGpuFixture.draws > 0 && localGpuFixture.vertices > 0),
        'combined GPU hooks did not receive real Rust triangles and draw');
    } else if (index === 0 || index === profiles.length - 1) await visibleTerrain();
    const line = `Fresh local ${index + 1}: <b>literal</b>`;
    const bar = `Current overlay ${index + 1}`;
    if (profile.chat) {
      entry.peer.sendPlay(literal(0x79, line, [0]));
      entry.peer.sendPlay(literal(0x57, bar));
    }
    if (profile.inventory) {
      entry.peer.sendPlay(inventory(index + 2));
      entry.peer.sendPlay(Buffer.from([0x69, 0])); // Set Held Slot: first hotbar selection.
    }
    await fence(entry);
    if (profile.chat) {
      await until(async () => await chat.count() === 1 && (await chat.textContent()) === line &&
        await action.isVisible() && (await action.textContent()) === bar, 'literal chat and overlay not visible');
      assert.equal(await page.locator('#fixture-system-chat b, #fixture-action-bar a').count(), 0);
    } else {
      assert.equal(await chat.count(), 0);
      assert.equal(await action.isHidden(), true);
    }
    if (profile.inventory) {
      await until(async () => await readonly.isVisible() &&
        (await firstSlot.textContent())?.includes(`${index + 2} items`), 'authoritative read-only inventory not visible');
      assert.equal(await firstSlot.getAttribute('aria-current'), 'true');
    } else {
      assert.ok(await firstSlot.count() === 0 || !(await firstSlot.textContent()).includes('items'));
    }

    if (index === 0) {
      await canvas.focus();
      await page.keyboard.press('2');
      await canvas.click({ button: 'right' });
      await canvas.click({ button: 'left' });
      await fence(entry);
      assert.equal(await firstSlot.getAttribute('aria-current'), 'true', 'read-only hotkey must not change selected slot');
      assert.match(await firstSlot.textContent(), /2 items/);
    }
    if (profile.move) {
      await canvas.focus();
      await page.keyboard.down('w');
      try { await until(() => entry.peer.movement.some(pose => pose.z < 11.93), 'trusted W did not reach the Java Play wire'); }
      finally { await page.keyboard.up('w'); }
    } else {
      assert.equal(entry.peer.movement.some(pose => Math.abs(pose.z - 12) > 0.01), false);
    }
    if (profile.loss) await loseRenderer(entry);
    else await finish(entry, profile.complete);
  }
  if (mockReject) assert.equal(await page.evaluate(() => localGpuFixture.attempts), 1);
  if (mockGpu && !mockReject) assert.equal(await page.evaluate(() => localGpuFixture.attempts), 1,
    'explicit retry after loss must bypass the GPU bootstrap');
  if (realGpu) assert.ok(requests.filter(url => url === '/webgpu.js').length > gpuRequestsBeforeJoin,
    'production helper was genuinely attempted after the trusted join');
  assert.deepEqual(sockets, Array(profiles.length).fill(endpoint), 'each trusted Join opened exactly one fixed same-origin socket');
  assert.equal(canonicalDocuments - beforeCanonical, 1, 'every reconnect reused the same document');
  assert.deepEqual(failures, []);
  console.log(`Packaged local play ${mode}: trusted one-socket Join, preserved live proofs and cleanup${expectsGpu ? ', loss without redial and trusted WebGL2 retry' : ''}.`);
} finally {
  await browser?.close();
  for (const socket of relay.clients) socket.terminate();
  await new Promise(resolve => relay.close(resolve));
  await new Promise(resolve => site.close(resolve));
}
