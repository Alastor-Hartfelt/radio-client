import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { test } from 'node:test';
import { chromium } from 'playwright';

const assets = new Map([
  ['/local-preview.html', 'text/html'],
  ['/local-preview.js', 'text/javascript'],
  ['/pkg/radio_rust_web.js', 'text/javascript'],
  ['/pkg/radio_rust_web_bg.wasm', 'application/wasm'],
]);

test('Local Preview WebGPU bridge takes only renderer hooks and rejects invalid or canceled routes before dialing', {timeout: 14000}, async () => {
  let upgrades = 0;
  const server = createServer(async (req, res) => {
    const type = assets.get(req.url);
    if (req.method !== 'GET' || !type) return res.writeHead(404).end();
    try {
      const body = await readFile(new URL('../site' + req.url, import.meta.url));
      return res.writeHead(200, { 'content-type': type }).end(body);
    } catch {
      return res.writeHead(500).end();
    }
  });
  server.on('upgrade', (_req, socket) => { upgrades++; socket.destroy(); });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  const origin = 'http://127.0.0.1:' + server.address().port;
  let browser;
  try {
    browser = await chromium.launch({timeout: 6000, args: [
      '--disable-background-networking',
      '--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1',
    ]});
    const page = await browser.newPage({serviceWorkers:'block'});
    await page.route('**/*', route => {
      const request = route.request();
      if (request.method() === 'GET' && new URL(request.url()).origin === origin) return route.continue();
      return route.abort();
    });
    await page.addInitScript(() => {
      globalThis.previewWebGpuDialAttempts = 0;
      globalThis.WebSocket = new Proxy(WebSocket, {
        construct() {
          ++globalThis.previewWebGpuDialAttempts;
          throw new Error('A rejected Local Preview WebGPU bridge attempted a WebSocket');
        },
      });
    });
    await page.goto(origin + '/local-preview.html');
    const cases = [
      ['/local-preview.html', true, 'local preview WebGPU aborted'],
      ['/local-preview.html?server=elsewhere', false, 'Local preview requires the exact numeric-loopback page'],
      ['/local-preview.html#other', false, 'Local preview requires the exact numeric-loopback page'],
      ['/local-play.html', false, 'Local preview requires the exact numeric-loopback page'],
    ];
    for (const [path, aborted, expected] of cases) {
      const result = await page.evaluate(async ({path, aborted}) => {
        const module = await import('/pkg/radio_rust_web.js');
        await module.default();
        history.replaceState(null, '', path);
        const control = new AbortController();
        if (aborted) control.abort('unused internal cancellation detail');
        let rejection;
        try {
          module.probe_eagler_local_preview_webgpu(() => {}, () => {}, control.signal);
        } catch (error) {
          rejection = String(error);
        }
        return {
          rejection, dials:globalThis.previewWebGpuDialAttempts,
          args:[module.probe_eagler_local_preview.length, module.probe_eagler_local_preview_webgpu.length],
        };
      }, {path, aborted});
      assert.deepEqual(result, {rejection:expected, dials:0, args:[0, 3]}, path);
    }
    assert.equal(upgrades, 0);
  } finally {
    await browser?.close();
    await new Promise(resolve => server.close(resolve));
  }
});
