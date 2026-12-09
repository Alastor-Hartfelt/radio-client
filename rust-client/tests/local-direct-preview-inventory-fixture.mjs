// Packaged Local Preview read-only inventory; independent synthetic upstream, no real proxy.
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
  console.error('Synthetic Local Preview inventory exceeded its bounded deadline.');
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
    const record = { ws, closed: false, outgoing: [] };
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
        assert.ok(binary && bytes.length && record.outgoing.length < 256);
        record.outgoing.push(bytes[0]);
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
const oneStone = Buffer.from([1, 1, 0, 0]);
const oneDirt = Buffer.from([1, 55, 0, 0]);
const full = (revision, slots) => {
  const indices = Array.from({ length: 46 }, (_, index) => slots.get(index) ?? Buffer.from([0]));
  return Buffer.concat([Buffer.from([0x12, 0, revision, 46]), ...indices, Buffer.from([0])]);
};
const held = index => Buffer.from([0x69, index]);
const foreign = Buffer.from([0x12, 1, 2, 0, 0]); // Known, structurally valid foreign menu with no items.
const notice = 'Inventory inspection leaves notices alone';
const noticeText = Buffer.from(notice, 'ascii');
const systemNotice = Buffer.concat([Buffer.from([0x79, 8, 0, noticeText.length]), noticeText, Buffer.from([0])]);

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
  const allowed = new Set([url, ...['/local-preview.js', '/local-preview.css', '/pkg/radio_rust_web.js',
    '/pkg/radio_rust_web_bg.wasm', '/favicon.ico'].map(path => origin + path)]);
  async function restrictedPage(options) {
    const page = await browser.newPage({ serviceWorkers: 'block', ...options });
    // This witness requires real WebGL2 pixels and an exact request set.
    await page.addInitScript(() => Object.defineProperty(navigator, 'gpu', {value: undefined}));
    await page.route('**/*', route => {
      if (route.request().method() === 'GET' && allowed.has(route.request().url())) return route.continue();
      faults++;
      return route.abort();
    });
    page.on('pageerror', () => { faults++; });
    return page;
  }
  const page = await restrictedPage({ viewport: { width: 1100, height: 760 } });
  page.setDefaultTimeout(3000);
  let sockets = 0;
  page.on('websocket', ws => {
    if (ws.url() !== wsUrl) faults++;
    sockets++;
  });
  await page.goto(url);
  const details = page.locator('#local-preview-inventory');
  const summary = details.locator(':scope > summary');
  const waiting = details.locator('#local-preview-inventory-status');
  const panel = details.locator('#local-preview-inventory-view #fixture-readonly-inventory');
  const hotbar = panel.locator('#fixture-readonly-hotbar');
  const gear = panel.getByRole('list', { name: 'Armor and offhand' });
  const gearRow = label => gear.getByRole('listitem').filter({ hasText: new RegExp(`^${label}:`) });
  const row = position => hotbar.locator(`[data-slot="${position}"]`);
  const notices = page.locator('#local-preview-notices #fixture-system-chat');
  const canvas = page.locator('#game');
  const join = page.locator('#local-preview-join'), leave = page.locator('#local-preview-leave');
  const attached = (selector, timeout = 4500) => page.locator(selector).waitFor({ state: 'attached', timeout });
  const visible = locator => locator.waitFor({ state: 'visible', timeout: 3000 });
  const hidden = locator => locator.waitFor({ state: 'hidden', timeout: 3000 });
  const isOpen = () => details.evaluate(node => node.open);
  async function start(expected) {
    await join.click();
    await attached('#local-preview-status[data-state=active]', 8500);
    assert.equal(sockets, expected);
    assert.equal(sessions.length, expected);
    assert.equal(await page.locator('#status').getAttribute('data-renderer'), 'webgl2');
    assert.ok(Number(await canvas.getAttribute('data-vertices')) > 0);
    await visible(summary);
    assert.equal((await summary.textContent()).trim(), 'Inventory (read-only)');
    assert.equal(await isOpen(), false);
    await canvas.focus();
    await attached('#game[data-grounded=true]');
    const record = sessions[expected - 1];
    await until(() => record.peer.chunkAcks === 1 && record.peer.keepAliveReplies === 1, 2300);
    return record;
  }
  async function heartbeat(record) {
    const expected = record.peer.keepAliveReplies + 1;
    record.peer.keepAlive();
    await until(() => record.peer.keepAliveReplies === expected, 2200);
  }
  async function waitForAuthority() {
    await visible(waiting);
    assert.equal((await waiting.textContent()).trim(), 'Waiting for inventory from the server.');
    assert.equal(await panel.count(), 0);
  }

  await attached('#local-preview-status[data-state=idle]');
  assert.equal(await details.count(), 1);
  await hidden(details);
  const first = await start(1);
  await heartbeat(first); // Drain focused stationary pose before no-write fence.
  const beforeInspect = first.outgoing.length;
  const originalCamera = await canvas.getAttribute('data-camera');
  const builds = await canvas.getAttribute('data-terrain-mesh-builds');
  await summary.click();
  assert.equal(await isOpen(), true);
  await waitForAuthority();

  first.peer.sendPlay(systemNotice);
  await visible(notices);
  first.peer.sendPlay(full(1, new Map([[36, oneStone], [37, oneDirt]])));
  await heartbeat(first);
  await waitForAuthority(); // Full menu alone is not an explicit server-held slot.
  first.peer.sendPlay(held(1));
  await visible(panel);
  assert.equal(await hotbar.getByRole('listitem').count(), 9);
  assert.equal(await row(1).textContent(), 'Slot 1: 1 item');
  assert.equal(await row(2).textContent(), 'Slot 2: 1 item');
  assert.equal(await row(3).textContent(), 'Slot 3: empty');
  assert.equal(await row(2).getAttribute('aria-current'), 'true');
  assert.equal(await row(1).getAttribute('aria-current'), null);
  assert.equal(await gear.getByRole('listitem').count(), 5);
  assert.equal(await gearRow('Offhand').textContent(), 'Offhand: empty');
  assert.equal(await panel.locator('button, a, input, select, textarea, [contenteditable], [tabindex]').count(), 0);

  // Rows are deliberately pointer-transparent. A real click at the row's
  // on-screen position must hit the surrounding passive view, not a slot.
  await row(1).scrollIntoViewIfNeeded();
  const slotBox = await row(1).boundingBox();
  assert.ok(slotBox);
  const slotPoint = { x: slotBox.x + slotBox.width / 2, y: slotBox.y + slotBox.height / 2 };
  assert.ok(await page.evaluate(({ x, y }) => document.elementFromPoint(x, y)?.id === 'local-preview-inventory-view', slotPoint));
  await page.mouse.click(slotPoint.x, slotPoint.y);
  await page.keyboard.press('Digit1');
  await summary.focus();
  await page.keyboard.press('Space');
  assert.equal(await isOpen(), false);
  await summary.focus();
  await page.keyboard.press('Enter');
  assert.equal(await isOpen(), true);
  assert.equal(await row(2).getAttribute('aria-current'), 'true');
  assert.equal(await canvas.getAttribute('data-camera'), originalCamera);
  assert.equal(await canvas.getAttribute('data-terrain-mesh-builds'), builds);
  await heartbeat(first);
  assert.deepEqual(first.outgoing.slice(beforeInspect), [0x1c, 0x1c]);

  first.peer.sendPlay(foreign);
  await heartbeat(first);
  await waitForAuthority();
  assert.equal(await page.locator('#local-preview-status').getAttribute('data-state'), 'active');
  first.peer.sendPlay(full(3, new Map([[5, oneStone], [36, oneDirt], [45, oneStone]])));
  await heartbeat(first);
  await waitForAuthority(); // Old selection must not reappear with a new snapshot.
  first.peer.sendPlay(held(0));
  await visible(panel);
  assert.equal(await row(1).getAttribute('aria-current'), 'true');
  assert.equal(await row(2).textContent(), 'Slot 2: empty');
  assert.equal(await gearRow('Head').textContent(), 'Head: 1 item');
  assert.equal(await gearRow('Offhand').textContent(), 'Offhand: 1 item');
  assert.equal(await gearRow('Feet').textContent(), 'Feet: empty');
  assert.equal(await notices.locator('li').textContent(), notice);
  await heartbeat(first);
  assert.ok(first.outgoing.slice(beforeInspect).every(id => id === 0x1c));
  assert.equal(sockets, 1);

  await leave.click();
  await attached('#local-preview-status[data-state=closed]', 6500);
  await until(() => first.closed, 2000);
  await hidden(details);
  assert.equal(await isOpen(), false);
  assert.equal(await panel.count(), 0);
  await attached('#local-preview-status[data-can-join=true]', 6500);
  assert.equal(sockets, 1);
  const second = await start(2);
  assert.equal(await panel.count(), 0);
  assert.equal(await notices.locator('li').count(), 0);
  await summary.click();
  await waitForAuthority();
  await heartbeat(second);
  assert.equal(await panel.count(), 0);
  await leave.click();
  await attached('#local-preview-status[data-state=closed]', 6500);
  await until(() => second.closed, 2000);
  assert.equal(sockets, 2);
  assert.equal(sessions.length, 2);
  assert.equal(faults, 0);
  console.log('Synthetic Local Preview: read-only inventory needs current menu and held slot, foreign menu retires it, notices and traffic stay read-only, and rejoin clears.');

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
