import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { test } from 'node:test';
import { chromium } from 'playwright';

const source = new Map([
  ['/local-craft.html', 'text/html'],
  ['/local-craft.js', 'text/javascript'],
  ['/local-play.html', 'text/html'],
  ['/local-play.js', 'text/javascript'],
  ['/pkg/radio_rust_web.js', 'text/javascript'],
  ['/pkg/radio_rust_web_bg.wasm', 'application/wasm'],
]);

test('the packaged crafting page and exported bridge deny altered origins and noncrafting routes', async () => {
  const traffic = [];
  let upgrades = 0;
  const site = createServer(async (request, reply) => {
    const { pathname } = new URL(request.url, 'http://127.0.0.1');
    traffic.push(pathname);
    const mime = source.get(pathname);
    if (!mime) return reply.writeHead(404).end();
    try {
      const bytes = await readFile(new URL('../site' + pathname, import.meta.url));
      return reply.writeHead(200, { 'content-type': mime }).end(bytes);
    } catch {
      return reply.writeHead(500).end();
    }
  });
  site.on('upgrade', (_, socket) => {
    ++upgrades;
    socket.destroy();
  });
  await new Promise(resolve => site.listen(0, '127.0.0.1', resolve));
  const origin = 'http://127.0.0.1:' + site.address().port;
  let browser;
  try {
    browser = await chromium.launch();
    const page = await browser.newPage();
    await page.addInitScript(() => {
      globalThis.craftDialAttempts = 0;
      globalThis.WebSocket = new Proxy(WebSocket, {
        construct() {
          ++globalThis.craftDialAttempts;
          throw new Error('a blocked crafting route tried to open a socket');
        },
      });
    });
    for (const where of [
      origin + '/local-craft.html?server=unrelated',
      origin + '/local-craft.html#other',
      origin.replace('127.0.0.1', 'localhost') + '/local-craft.html',
      origin + '/local-play.html',
    ]) {
      traffic.length = 0;
      await page.goto(where);
      if (where.includes('/local-craft.html')) {
        assert.equal(await page.locator('#local-session-status').getAttribute('data-state'), 'blocked');
        assert.equal(await page.locator('#local-join').isDisabled(), true);
        await page.locator('#local-join').dispatchEvent('click');
      }
      assert.equal(traffic.some(name => name.startsWith('/pkg/')), false, 'the page eagerly loaded Wasm');
      const result = await page.evaluate(async () => {
        const wasm = await import('/pkg/radio_rust_web.js');
        await wasm.default();
        let rejection = '';
        try { await wasm.probe_eagler_local_craft_table(); }
        catch (error) { rejection = String(error); }
        return { rejection, dials: globalThis.craftDialAttempts };
      });
      assert.deepEqual(result, { rejection: 'craft table requires the exact loopback fixture page', dials: 0 }, where);
    }
    assert.equal(upgrades, 0);
  } finally {
    await browser?.close();
    await new Promise(resolve => site.close(resolve));
  }
});
