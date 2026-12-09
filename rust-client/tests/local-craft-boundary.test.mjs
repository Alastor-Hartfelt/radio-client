import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { test } from 'node:test';
import { chromium } from 'playwright';

const source = new Map([
  ['/local-craft.html', 'text/html'],
  ['/local-craft.js', 'text/javascript'],
  ['/local-door.html', 'text/html'],
  ['/local-door.js', 'text/javascript'],
  ['/local-play.html', 'text/html'],
  ['/local-play.js', 'text/javascript'],
  ['/pkg/radio_rust_web.js', 'text/javascript'],
  ['/pkg/radio_rust_web_bg.wasm', 'application/wasm'],
]);

async function checkBoundary({ pagePath, otherPath, exportName, failure }) {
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
      origin + pagePath + '?server=unrelated',
      origin + pagePath + '#other',
      origin.replace('127.0.0.1', 'localhost') + pagePath,
      origin + otherPath,
    ]) {
      traffic.length = 0;
      await page.goto(where);
      if (where.includes(pagePath)) {
        assert.equal(await page.locator('#local-session-status').getAttribute('data-state'), 'blocked');
        assert.equal(await page.locator('#local-join').isDisabled(), true);
        await page.locator('#local-join').dispatchEvent('click');
      }
      assert.equal(traffic.some(name => name.startsWith('/pkg/')), false, 'the page eagerly loaded Wasm');
      const result = await page.evaluate(async name => {
        const wasm = await import('/pkg/radio_rust_web.js');
        await wasm.default();
        let rejection = '';
        try { await wasm[name](); }
        catch (error) { rejection = String(error); }
        return { rejection, dials: globalThis.craftDialAttempts };
      }, exportName);
      assert.deepEqual(result, { rejection: failure, dials: 0 }, where);
    }
    assert.equal(upgrades, 0);
  } finally {
    await browser?.close();
    await new Promise(resolve => site.close(resolve));
  }
}
test('the packaged crafting page and Wasm deny altered or unrelated routes', () => checkBoundary({
  pagePath: '/local-craft.html',
  otherPath: '/local-play.html',
  exportName: 'probe_eagler_local_craft_table',
  failure: 'craft table requires the exact loopback fixture page',
}));

test('the packaged door page and Wasm deny altered or unrelated routes', () => checkBoundary({
  pagePath: '/local-door.html',
  otherPath: '/local-craft.html',
  exportName: 'probe_eagler_local_door',
  failure: 'door requires the exact loopback fixture page',
}));

test('the opt-in half-step Wasm denies mismatched page, socket and profile before dialing', async () => {
  const path = '/local-half-step.html';
  let upgrades = 0;
  const site = createServer(async (request, reply) => {
    const { pathname } = new URL(request.url, 'http://127.0.0.1');
    if (pathname === path || pathname === '/other.html') {
      return reply.writeHead(200, { 'content-type': 'text/html' }).end('<!doctype html>');
    }
    if (!pathname.startsWith('/pkg/') || !source.has(pathname)) {
      return reply.writeHead(404).end();
    }
    try {
      const bytes = await readFile(new URL('../site' + pathname, import.meta.url));
      return reply.writeHead(200, { 'content-type': source.get(pathname) }).end(bytes);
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
  const endpoint = origin.replace(/^http:/, 'ws:') + '/local-direct-half-step';
  let browser;
  try {
    browser = await chromium.launch();
    const page = await browser.newPage();
    await page.addInitScript(() => {
      globalThis.stepDials = 0;
      globalThis.WebSocket = new Proxy(WebSocket, {
        construct() {
          ++globalThis.stepDials;
          throw new Error('an invalid half-step route tried to dial');
        },
      });
    });
    for (const [pageUrl, socketUrl, username] of [
      [origin + path + '?other=1', endpoint, 'Radio'],
      [origin + path + '#other', endpoint, 'Radio'],
      [origin + '/other.html', endpoint, 'Radio'],
      [origin + path, endpoint + '?other=1', 'Radio'],
      [origin + path, endpoint.replace('/local-direct-half-step', '/other'), 'Radio'],
      [origin + path, endpoint.replace('127.0.0.1', 'localhost'), 'Radio'],
      [origin + path, endpoint, 'Alternate'],
    ]) {
      await page.goto(pageUrl);
      const result = await page.evaluate(async ([url, name]) => {
        const wasm = await import('/pkg/radio_rust_web.js');
        await wasm.default();
        let failure = '';
        try { await wasm.probe_eagler_local_half_step(url, name); }
        catch (error) { failure = String(error); }
        return { failure, dials: globalThis.stepDials };
      }, [socketUrl, username]);
      assert.match(result.failure, /half-step requires its exact loopback page, peer and Radio profile/);
      assert.equal(result.dials, 0, 'invalid probe attempted a WebSocket connection');
    }
    assert.equal(upgrades, 0);
  } finally {
    await browser?.close();
    await new Promise(resolve => site.close(resolve));
  }
});
