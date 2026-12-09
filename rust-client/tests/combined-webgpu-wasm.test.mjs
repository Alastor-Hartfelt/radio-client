import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import http from 'node:http';
import { test } from 'node:test';
import { chromium } from 'playwright';

const packaged = new Map([
  ['/local-play.html', 'text/html'],
  ['/local-play.js', 'text/javascript'],
  ['/pkg/radio_rust_web.js', 'text/javascript'],
  ['/pkg/radio_rust_web_bg.wasm', 'application/wasm'],
]);

test('combined WebGPU bindings reject invalid page routes and pre-aborted local joins before any dial', async () => {
  let upgrades = 0;
  const server = http.createServer(async (req, res) => {
    const pathname = new URL(req.url, 'http://127.0.0.1').pathname;
    const type = packaged.get(pathname);
    if (!type) return res.writeHead(404).end();
    try {
      const body = await readFile(new URL('../site' + pathname, import.meta.url));
      return res.writeHead(200, { 'content-type': type }).end(body);
    } catch {
      return res.writeHead(500).end();
    }
  });
  server.on('upgrade', (_req, socket) => {
    upgrades++;
    socket.destroy();
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  const origin = 'http://127.0.0.1:' + server.address().port;
  const url = origin + '/local-play.html';
  let browser;
  try {
    browser = await chromium.launch();
    const page = await browser.newPage();
    await page.addInitScript(() => {
      globalThis.combinedWasmDialAttempts = 0;
      globalThis.WebSocket = new Proxy(WebSocket, {
        construct() {
          globalThis.combinedWasmDialAttempts++;
          throw new Error('A rejected Wasm bridge call attempted a WebSocket');
        },
      });
    });
    for (const [tail, aborted, expected] of [
      ['', true, 'combined WebGPU fixture aborted'],
      ['?remote=127.0.0.1', false, 'combined play requires the exact loopback fixture page'],
      ['#other', false, 'combined play requires the exact loopback fixture page'],
    ]) {
      await page.goto(url + tail);
      const result = await page.evaluate(async aborted => {
        const module = await import('/pkg/radio_rust_web.js');
        await module.default();
        const control = new AbortController();
        if (aborted) control.abort('fixture-only private abort reason');
        let rejection;
        try {
          await module.probe_eagler_local_combined_play_webgpu(() => {}, () => {}, control.signal);
        } catch (error) {
          rejection = String(error);
        }
        return { rejection, dials: globalThis.combinedWasmDialAttempts };
      }, aborted);
      assert.deepEqual(result, { rejection: expected, dials: 0 }, url + tail);
    }
    assert.equal(upgrades, 0);
  } finally {
    await browser?.close();
    await new Promise(resolve => server.close(resolve));
  }
});
