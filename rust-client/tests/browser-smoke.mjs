import assert from 'node:assert/strict';
import { lstat, readdir, readFile, realpath } from 'node:fs/promises';
import http from 'node:http';
import path from 'node:path';
import { chromium } from 'playwright';
import { PNG } from 'pngjs';

const mode = process.argv[2] ?? 'webgl2';
const args = process.argv.slice(3);
assert.ok(args.length === 0 || (args.length === 2 && args[0] === '--static-artifact' && path.isAbsolute(args[1])));
const staticArtifact = args.length === 2;
const site = staticArtifact ? args[1] : path.resolve('site');
const allowed = new Map([
  ['/', ['index.html', 'text/html; charset=utf-8']],
  ['/webgpu.js', ['webgpu.js', 'text/javascript; charset=utf-8']],
  ['/pkg/radio_rust_web.js', ['pkg/radio_rust_web.js', 'text/javascript; charset=utf-8']],
  ['/pkg/radio_rust_web_bg.wasm', ['pkg/radio_rust_web_bg.wasm', 'application/wasm']]
]);
if (staticArtifact) {
  // Validate the real served tree, not just the allowlist in this test server.
  assert.equal(await realpath(site), site);
  assert.ok((await lstat(site)).isDirectory());
  assert.deepEqual((await readdir(site)).sort(), ['index.html','pkg','webgpu.js']);
  assert.ok((await lstat(path.join(site, 'pkg'))).isDirectory());
  assert.deepEqual((await readdir(path.join(site, 'pkg'))).sort(), ['radio_rust_web.js','radio_rust_web_bg.wasm']);
  for (const [file] of allowed.values()) assert.ok((await lstat(path.join(site, file))).isFile(), file);
}
const server = http.createServer(async (req, res) => {
  const file = allowed.get(new URL(req.url, 'http://localhost').pathname);
  if (!file) { res.writeHead(404).end(); return; }
  try {
    const body = await readFile(path.join(site, file[0]));
    res.writeHead(200, { 'Content-Type': file[1], 'X-Content-Type-Options':'nosniff' }).end(body);
  } catch {
    res.writeHead(500).end();
  }
});
await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
let browser;
try {
  browser = await chromium.launch({
    args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist', ...(mode === 'webgpu' ? ['--enable-unsafe-webgpu','--use-webgpu-adapter=swiftshader'] : [])]
  });
  const page = await browser.newPage({ viewport: { width: 1000, height: 750 }, serviceWorkers:'block' });
  const errors = [];
  page.on('pageerror', err => errors.push(err.message));
  // The packaged home page must be self-contained, even when WebGPU fails.
  // Reject any new runtime asset before it can leave the fixture origin.
  const origin = 'http://127.0.0.1:' + server.address().port;
  const fetched = new Set();
  if (staticArtifact) {
    for (const missing of ['/local-preview.html','/local-sandbox.html','/local-survival-sandbox.html',
      '/local-secure-profile.html','/local-secure-sandbox.html','/local-direct-secure-sandbox','/local-secure-sandbox-rejoin','/local-secure-survival.html','/local-direct-secure-survival','/local-profile-select.html','/local-profile-select.js','/local-direct-secure-profile','/pkg/radio_rust_web.d.ts','/build.py']) {
      const response = await fetch(origin + missing, {redirect:'manual'});
      assert.equal(response.status, 404, missing);
      await response.arrayBuffer();
    }
    const wasm = await fetch(origin + '/pkg/radio_rust_web_bg.wasm', {redirect:'manual'});
    assert.equal(wasm.status, 200);
    assert.equal(wasm.headers.get('content-type'), 'application/wasm');
    assert.equal(wasm.headers.get('x-content-type-options'), 'nosniff');
    const header = new Uint8Array(await wasm.arrayBuffer(),0,8);
    assert.deepEqual([...header], [0,97,115,109,1,0,0,0], 'expected a WebAssembly v1 binary');
  }
  await page.route('**/*', route => {
    const url = new URL(route.request().url());
    if (url.origin !== origin || !allowed.has(url.pathname)) {
      errors.push('unexpected standalone runtime request: ' + url.origin + url.pathname);
      return route.abort();
    }
    fetched.add(url.pathname);
    return route.continue();
  });
  await page.routeWebSocket('**/*', ws => {
    errors.push('standalone preview opened an unexpected WebSocket');
    return ws.close();
  });
  // Register before navigation; this measures the browser's first observed
  // ready state, rather than including Playwright's polling and PNG readback.
  await page.addInitScript(() => {
    const observer = new MutationObserver(() => {
      if (document.querySelector('#status')?.dataset.state !== 'ready') return;
      performance.mark('radio-fixture-ready');
      observer.disconnect();
    });
    observer.observe(document, { subtree: true, attributes: true, attributeFilter: ['data-state'] });
  });
  if (mode === 'unavailable') {
    await page.addInitScript(() => Object.defineProperty(navigator, 'gpu', { value: undefined }));
  }
  if (mode === 'context-failed') {
    await page.addInitScript(() => {
      Object.defineProperty(globalThis, 'GPUBufferUsage', { value: { VERTEX: 1, COPY_DST: 2, UNIFORM: 4 } });
      const device = {
        pushErrorScope() {}, popErrorScope: async () => null, createShaderModule: () => ({}),
        createRenderPipelineAsync: async () => ({ getBindGroupLayout: () => ({}) }),
        createBuffer: () => ({ destroy() {} }), createBindGroup: () => ({}),
        queue: { writeBuffer() {} }, destroy() {},
        addEventListener() {}, removeEventListener() {}, lost: new Promise(() => {}),
        limits: { maxBufferSize: 32 * 1024 * 1024, maxTextureDimension2D: 4096 },
      };
      Object.defineProperty(navigator, 'gpu', { value: {
        requestAdapter: async () => ({ requestDevice: async () => device }),
        getPreferredCanvasFormat: () => 'bgra8unorm',
      } });
      const getContext = HTMLCanvasElement.prototype.getContext;
      HTMLCanvasElement.prototype.getContext = function (kind, ...args) {
        if (kind !== 'webgpu') return getContext.call(this, kind, ...args);
        globalThis.claimedGpuCanvas = this;
        return { configure() { throw new Error('fixture WebGPU context configuration failed'); }, unconfigure() {} };
      };
    });
  }
  const query = ['webgl2','webgpu'].includes(mode) ? '?renderer=' + mode : '';
  await page.goto(origin + '/' + query, { waitUntil: 'load' });
  const status = page.locator('#status');
  await page.waitForFunction(() => ['ready','error'].includes(document.querySelector('#status')?.dataset.state), null, { timeout: 15000 });
  assert.equal(await status.getAttribute('data-state'), 'ready', await status.textContent());
  const readyMs = await page.evaluate(() => performance.getEntriesByName('radio-fixture-ready')[0]?.startTime);
  assert.ok(Number.isFinite(readyMs) && readyMs >= 0, 'browser never observed fixture readiness');
  console.log('Chromium ' + mode + ': isolated first ready at ' + readyMs.toFixed(1) + ' ms (loopback, one sample).');
  assert.equal(await status.getAttribute('data-renderer'), mode === 'webgpu' ? 'webgpu' : 'webgl2');
  if (mode === 'unavailable') assert.match(await status.getAttribute('data-fallback'), /unavailable/i);
  if (mode === 'context-failed') {
    assert.match(await status.getAttribute('data-fallback'), /fixture WebGPU context configuration failed/);
    assert.equal(await page.evaluate(() => Boolean(globalThis.claimedGpuCanvas) &&
      globalThis.claimedGpuCanvas !== document.querySelector('#game')), true);
  }
  const canvas = page.locator('#game');
  assert.ok(Number(await canvas.getAttribute('data-vertices')) > 0, 'no generated voxel triangles');
  const before = PNG.sync.read(await canvas.screenshot());
  let groundPixels = 0;
  for (let i = 0; i < before.data.length; i += 4) {
    const [r, g, b] = [before.data[i], before.data[i + 1], before.data[i + 2]];
    if (g > b + 14 && g > r + 8) groundPixels++;
  }
  assert.ok(groundPixels > 50, 'expected terrain pixels, not just a clear sky');
  await canvas.focus();
  const camera = await canvas.getAttribute('data-camera');
  const frame = Number(await canvas.getAttribute('data-frame'));
  assert.ok(camera, 'missing camera startup state');
  await page.keyboard.down('w');
  try {
    await page.waitForFunction(({ camera, frame }) => {
      const canvas = document.querySelector('#game');
      return canvas?.dataset.camera !== camera && Number(canvas?.dataset.frame) > frame;
    }, { camera, frame }, { timeout: 4000 });
  } finally {
    await page.keyboard.up('w');
  }
  const after = PNG.sync.read(await canvas.screenshot());
  assert.equal(after.width, before.width);
  assert.equal(after.height, before.height);
  assert.ok(!after.data.equals(before.data), 'W input changed state but did not change the rendered image');
  const expectedPaths = [...allowed.keys()].filter(name => !['webgl2','unavailable'].includes(mode) || name !== '/webgpu.js');
  assert.deepEqual([...fetched].sort(), expectedPaths.sort(), 'standalone preview must fetch exactly its Rust/Wasm startup files');
  assert.deepEqual(errors, [], 'startup or browser errors');
  console.log('Chromium ' + mode + ': Rust terrain rendered and W moved the camera.');
} finally {
  await browser?.close();
  await new Promise(resolve => server.close(resolve));
}
