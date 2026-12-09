// Packaged Local Craft, independent synthetic Direct protocol peer.
// Only deadline callbacks and the monotonic reading are advanced by the test.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { once } from 'node:events';
import { setTimeout as delay } from 'node:timers/promises';
import { test } from 'node:test';
import { chromium } from 'playwright';
import { WebSocketServer } from 'ws';
import { createDirectInteractivePeer } from './direct-interactive-peer.mjs';

const host = '127.0.0.1';
const route = '/local-direct-craft';
const mime = new Map([
  ['/local-craft.html', 'text/html'],
  ['/local-craft.js', 'text/javascript'],
  ['/pkg/radio_rust_web.js', 'text/javascript'],
  ['/pkg/radio_rust_web_bg.wasm', 'application/wasm'],
]);

test('Local Craft earns one bounded lifetime only from its current owned draw', { timeout: 35000 }, async () => {
  let active;
  const faults = [];
  const relay = new WebSocketServer({ noServer: true, maxPayload: 4096 });
  const site = createServer(async (req, res) => {
    if (req.method !== 'GET' || !mime.has(req.url)) return res.writeHead(404).end();
    try {
      const body = await readFile(new URL('../site' + req.url, import.meta.url));
      res.writeHead(200, { 'content-type': mime.get(req.url) }).end(body);
    } catch { res.writeHead(500).end(); }
  });
  site.listen(0, host);
  await once(site, 'listening');
  const origin = 'http://' + host + ':' + site.address().port;
  const url = origin + '/local-craft.html';
  const endpoint = origin.replace(/^http:/, 'ws:') + route;
  site.on('upgrade', (request, socket, head) => {
    if (!active || active.wire || request.url !== route || request.headers.origin !== origin ||
        request.method !== 'GET' || request.socket.remoteAddress !== host) {
      faults.push('unexpected Local Craft socket');
      socket.destroy();
      return;
    }
    const owner = active;
    relay.handleUpgrade(request, socket, head, wire => {
      owner.wire = wire;
      wire.on('error', error => faults.push(error.message));
      wire.on('close', () => { owner.closed = true; });
      if (!owner.ready) return; // Deliberately withhold the handshake/terrain.
      const peer = owner.peer = createDirectInteractivePeer({ send: bytes => wire.send(bytes) });
      wire.on('message', (bytes, binary) => {
        try { peer.receive(bytes, binary); }
        catch (error) { faults.push(error.message); wire.close(1002); }
      });
    });
  });
  const until = async (predicate, label) => {
    const end = performance.now() + 4200;
    do {
      assert.deepEqual(faults, [], label);
      if (await predicate()) return;
      await delay(18);
    } while (performance.now() < end);
    assert.fail(label);
  };
  let browser;
  try {
    browser = await chromium.launch({ timeout: 6000, args: [
      '--disable-background-networking',
      '--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1',
      '--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist',
    ] });
    const context = await browser.newContext({ viewport: { width: 1000, height: 800 }, serviceWorkers: 'block' });
    await context.route('**/*', request => {
      const req = request.request();
      if (req.method() === 'GET' && mime.has(req.url().slice(origin.length)) &&
          new URL(req.url()).origin === origin) return request.continue();
      faults.push('unexpected asset');
      return request.abort();
    });
    await context.addInitScript(() => {
      // Keep Chromium rendering and transport on the real clock. Only the
      // selected Wasm 15s callback and its single successor are virtualized.
      const realNow = performance.now.bind(performance);
      const realSet = window.setTimeout.bind(window);
      const realClear = window.clearTimeout.bind(window);
      const schedule = [];
      let jump = 0;
      let acceptingExtension = false;
      Object.defineProperty(performance, 'now', { value: () => realNow() + jump });
      window.setTimeout = (callback, ms, ...args) => {
        if ((ms === 15_000 && schedule.length === 0) || acceptingExtension) {
          schedule.push({ callback, ms, args, cleared: false, fired: false });
          return -schedule.length;
        }
        return realSet(callback, ms, ...args);
      };
      window.clearTimeout = id => {
        if (id < 0 && schedule[-id - 1]) schedule[-id - 1].cleared = true;
        else realClear(id);
      };
      globalThis.craftDeadlineProbe = {
        schedule: () => schedule.map(({ms, cleared, fired}) => ({ms, cleared, fired})),
        fire(index, addedTime) {
          const timer = schedule[index];
          if (!timer || timer.cleared || timer.fired) throw Error('unexpected or retired Craft timer');
          timer.fired = true;
          jump += addedTime;
          acceptingExtension = true;
          try { timer.callback(...timer.args); }
          finally { acceptingExtension = false; }
        },
      };
    });

    for (const mode of ['bounded', 'unready', 'hidden-stale-draw', 'lost-anchor']) {
      active = { ready: mode !== 'unready', closed: false };
      const page = await context.newPage();
      const sockets = [];
      page.on('websocket', wire => {
        sockets.push(wire.url());
        if (wire.url() !== endpoint) faults.push('unexpected Dial');
      });
      page.on('pageerror', error => faults.push(error.message));
      try {
        await page.goto(url);
        const status = page.locator('#local-session-status');
        const join = page.locator('#local-join');
        const canvas = page.locator('#game');
        const timers = () => page.evaluate(() => craftDeadlineProbe.schedule());
        const fire = (index, offset) => page.evaluate(([i, n]) => craftDeadlineProbe.fire(i, n), [index, offset]);
        await join.dispatchEvent('click');
        assert.deepEqual(sockets, []);
        assert.deepEqual(await timers(), []);
        await join.click();
        await until(async () => active.wire && (await timers()).length === 1, 'initial Craft timer missing');
        assert.deepEqual(await timers(), [{ms: 15_000, cleared: false, fired: false}]);
        if (active.ready) {
          await until(async () => active.peer?.keepAliveReplies === 1 && active.peer.chunkAcks === 1 &&
            await status.getAttribute('data-state') === 'active' &&
            await canvas.getAttribute('data-fixture-render-active') === 'true' &&
            Number(await canvas.getAttribute('data-vertices')) > 0, 'expected current actual Craft draw');
          assert.equal(await page.locator('#status').getAttribute('data-renderer'), 'webgl2');
        }
        if (mode === 'hidden-stale-draw') {
          await canvas.evaluate(node => { node.style.display = 'none'; });
          assert.equal(await canvas.evaluate(node => node.clientWidth), 0);
        }
        await fire(0, 15_000);
        if (mode === 'bounded' || mode === 'lost-anchor') {
          const after = await timers();
          assert.equal(after.length, 2, 'current healthy Craft did not earn exactly one extension');
          assert.ok(after[1].ms > 39_000 && after[1].ms <= 45_000, JSON.stringify(after));
          assert.equal(after[1].cleared, false);
          assert.equal(await status.getAttribute('data-state'), 'active');
          active.peer.keepAlive();
          await until(() => active.peer.keepAliveReplies === 2, 'post-15s signed keepalive was not echoed');
          assert.deepEqual(await timers(), after, 'heartbeat must not renew the deadline');
          if (mode === 'bounded') await fire(1, 45_000);
          else active.peer.forget();
        } else {
          assert.equal((await timers()).length, 1, 'unready or hidden stale draw earned time');
        }
        await until(async () => active.closed && await status.getAttribute('data-state') === 'error',
          'expiry or lost authority did not retire the scoped session as a failure');
        assert.equal(await join.isEnabled(), true);
        assert.deepEqual(sockets, [endpoint], 'expiry must not redial or provide clean completion');
        assert.deepEqual(faults, []);
      } finally { await page.close(); }
    }
  } finally {
    await browser?.close();
    for (const wire of relay.clients) wire.terminate();
    await new Promise(resolve => relay.close(resolve));
    await new Promise(resolve => site.close(resolve));
  }
});
