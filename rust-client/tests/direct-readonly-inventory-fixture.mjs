// Explicit local Direct Play only. This never connects to a real server.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { setTimeout as delay } from 'node:timers/promises';
import { chromium } from 'playwright';
import { WebSocketServer } from 'ws';
import { createDirectInteractivePeer, directInteractiveUsername } from './direct-interactive-peer.mjs';

const host = '127.0.0.1';
const routes = ['/fixture-readonly', '/fixture-readonly-invalid'];
const files = new Map([
  ['/pkg/radio_rust_web.js', 'text/javascript'],
  ['/pkg/radio_rust_web_bg.wasm', 'application/wasm'],
]);
const site = createServer(async ({ url }, response) => {
  if (url === '/') return response.writeHead(200, { 'Content-Type': 'text/html' }).end(
    '<!doctype html><p id="status"></p><canvas id="game" tabindex="0" style="width:640px;height:400px"></canvas>',
  );
  if (!files.has(url)) return response.writeHead(404).end();
  try {
    const bytes = await readFile(new URL('../site' + url, import.meta.url));
    response.writeHead(200, { 'Content-Type': files.get(url) }).end(bytes);
  } catch { response.writeHead(500).end(); }
});
const relay = new WebSocketServer({ noServer: true, maxPayload: 4096 });
const sessions = new Map();
const errors = [];
site.on('upgrade', (req, socket, head) => {
  if (!routes.includes(req.url) || sessions.has(req.url) ||
      req.headers.origin !== `http://${host}:${site.address().port}`) return socket.destroy();
  relay.handleUpgrade(req, socket, head, ws => relay.emit('connection', ws, req.url));
});
relay.on('connection', (socket, route) => {
  const peer = createDirectInteractivePeer({ send: body => socket.send(body) });
  const received = [];
  sessions.set(route, { socket, peer, received });
  socket.on('error', error => errors.push(error.message));
  socket.on('message', (body, binary) => {
    try {
      assert.ok(received.length < 80, 'unexpected inventory traffic');
      received.push(Buffer.from(body));
      peer.receive(body, binary);
    } catch (error) {
      errors.push(error.message);
      socket.close(1002, 'unexpected fixture packet');
    }
  });
});

// Exact 776 component bytes, including anvil repair cost 3; enchantment refs are synthetic.
const sword = Buffer.from('01bf07060103070406080001580b010800014c0d020003800102130300', 'hex');
const enchantedBook = Buffer.from('01fa0901002a020001800102', 'hex');
// Vanilla Brewing output: potion 1150, PotionContents 51, potion ref Healing 24.
const healing = Buffer.from('01fe080100330118000000', 'hex');
const invalid = Buffer.from('01bf07010013ffffffff0f', 'hex'); // Negative repair cost.
const empty = Buffer.from([0]);
const full = (state, first, second = empty, carried = empty) => Buffer.concat([
  Buffer.from([0x12, 0, state, 46]), Buffer.alloc(36), first, second, Buffer.alloc(8), carried,
]);
const slot = (state, value) => Buffer.concat([Buffer.from([0x14, 0, state, 0, 36]), value]);
const cursor = value => Buffer.concat([Buffer.from([0x60]), value]);
const playerSlot = (index, stack) => Buffer.concat([Buffer.from([0x6c, index]), stack]);

async function until(check, label) {
  const end = performance.now() + 4500;
  for (;;) {
    assert.deepEqual(errors, []);
    const result = await check();
    if (result) return result;
    if (performance.now() > end) assert.fail(label);
    await delay(15);
  }
}
async function bounded(work) {
  const stop = new AbortController();
  try {
    return await Promise.race([work, delay(4500, null, { signal: stop.signal }).then(() => assert.fail('probe did not settle'))]);
  } finally { stop.abort(); }
}
await new Promise((resolve, reject) => { site.once('error', reject); site.listen(0, host, resolve); });
const origin = `http://${host}:${site.address().port}`;
let browser;
try {
  browser = await chromium.launch({
    args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'],
  });
  for (const route of routes) {
    const page = await browser.newPage({ viewport: { width: 680, height: 520 } });
    const endpoint = origin.replace(/^http:/, 'ws:') + route;
    page.on('pageerror', error => errors.push(error.message));
    page.on('websocket', ws => { if (ws.url() !== endpoint) errors.push('unexpected WebSocket'); });
    await page.route('**/*', request => {
      if (new URL(request.request().url()).origin === origin || request.request().url() === endpoint) return request.continue();
      errors.push('nonfixture resource request');
      return request.abort();
    });
    await page.goto(origin);
    await page.evaluate(async ({ endpoint, username }) => {
      const wasm = await import('/pkg/radio_rust_web.js');
      await wasm.default();
      globalThis.inventoryResult = wasm.probe_eagler_local_readonly_inventory(endpoint, username)
        .then(ok => ({ ok }), error => ({ error: String(error) }));
    }, { endpoint, username: directInteractiveUsername });
    const session = await until(() => {
      const own = sessions.get(route);
      return own?.peer.keepAliveReplies === 1 && own;
    }, 'fixture did not enter rendered Play');
    const { peer, socket, received } = session;
    const panel = page.locator('#fixture-readonly-inventory');
    const settle = () => bounded(page.evaluate(() => inventoryResult));
    assert.equal(await panel.count(), 0, 'no report before an authoritative menu snapshot');
    const known = received.length;
    peer.sendPlay(full(1, sword));
    peer.sendPlay(Buffer.from([0x69, 0]));
    peer.keepAlive();
    await until(() => peer.keepAliveReplies === 2, 'inventory did not reach the heartbeat');
    assert.deepEqual(received.slice(known).map(body => body[0]), [0x1c]);
    assert.match(await panel.textContent(),
      /revision 1 · 1 occupied slots · 1 with components · 1 items · cursor 0 · selected 1/);
    assert.equal(await panel.locator('button,a,input,select').count(), 0, 'this report cannot submit a write');
    const hotbar = panel.getByRole('list', { name: 'Hotbar slots' });
    const rows = hotbar.getByRole('listitem');
    const row = position => rows.filter({ hasText: new RegExp(`^Slot ${position}:`) });
    assert.equal(await rows.count(), 9);
    assert.equal(await row(1).textContent(), 'Slot 1: 1 item, with components');
    assert.equal(await row(9).textContent(), 'Slot 9: empty');
    assert.equal(await row(1).getAttribute('aria-current'), 'true');
    const equipment = panel.getByRole('list', { name: 'Armor and offhand' });
    const gear = label => equipment.getByRole('listitem').filter({ hasText: new RegExp(`^${label}:`) });
    assert.equal(await equipment.getByRole('listitem').count(), 5);
    assert.equal(await gear('Offhand').textContent(), 'Offhand: empty');
    const headTextColor = await gear('Head').evaluate(node => getComputedStyle(node).color);

    if (route === routes[1]) {
      const beforeInvalid = received.length;
      peer.sendPlay(full(2, invalid));
      assert.match((await settle()).error ?? '', /InvalidRepairCost/);
      assert.equal(received.length, beforeInvalid);
      assert.equal(await panel.count(), 0, 'retired fixture removes only its own report');
    } else {
      const canvas = page.locator('#game');
      await canvas.focus();
      await page.keyboard.press('Digit2');
      const two = Buffer.from(sword);
      two[0] = 2;
      peer.sendPlay(slot(2, two));
      peer.sendPlay(cursor(enchantedBook));
      peer.keepAlive();
      await until(() => peer.keepAliveReplies === 3, 'inventory update did not reach heartbeat');
      assert.deepEqual(received.slice(known).map(body => body[0]), [0x1c, 0x1c], 'hotkey must not send a write');
      assert.match(await panel.textContent(),
        /revision 2 · 1 occupied slots · 1 with components · 2 items · cursor 1 \(with components\) · selected 1/);
      assert.ok(!(await panel.textContent()).includes('X'), 'wire component text is not put in the DOM');
      assert.equal(await row(1).textContent(), 'Slot 1: 2 items, with components');
      assert.equal(await row(2).textContent(), 'Slot 2: empty', 'cursor item is separate from hotbar');
      assert.equal(await row(1).getAttribute('aria-current'), 'true');
      assert.equal(await row(2).getAttribute('aria-current'), null, 'trusted Digit2 cannot replace server selection');

      const threePlain = Buffer.from([3, 1, 0, 0]);
      peer.sendPlay(full(3, two, threePlain, enchantedBook));
      peer.keepAlive();
      await until(() => peer.keepAliveReplies === 4, 'two-slot snapshot did not reach heartbeat');
      assert.equal(await row(1).textContent(), 'Slot 1: 2 items, with components');
      assert.equal(await row(2).textContent(), 'Slot 2: 3 items');
      const aggregate = await panel.locator('output').textContent();

      // Same state ID, cursor and aggregate counts, but authoritative positions reversed.
      peer.sendPlay(full(3, threePlain, two, enchantedBook));
      peer.keepAlive();
      await until(() => peer.keepAliveReplies === 5, 'reordered snapshot did not reach heartbeat');
      assert.equal(await row(1).textContent(), 'Slot 1: 3 items');
      assert.equal(await row(2).textContent(), 'Slot 2: 2 items, with components');
      assert.equal(await row(1).getAttribute('aria-current'), 'true');
      assert.equal(await panel.locator('output').textContent(), aggregate);
      assert.deepEqual(received.slice(known).map(body => body[0]), [0x1c, 0x1c, 0x1c, 0x1c]);
      assert.doesNotMatch(await panel.textContent(), /X|959/, 'wire names and item IDs never surface in the report');
      // Exact raw player inventory indices (not equipment packet ordinals):
      // main inventory 35, head 39, offhand 40, and internal-only body 41.
      const helmet = Buffer.from('01d60701002c00b02e26', 'hex'); // Stock red-dyed leather helmet.
      const beforeGear = received.length;
      peer.sendPlay(playerSlot(39, helmet));
      peer.sendPlay(playerSlot(40, sword));
      peer.sendPlay(playerSlot(35, Buffer.from([5, 1, 0, 0])));
      peer.sendPlay(playerSlot(41, helmet));
      peer.keepAlive();
      await until(() => peer.keepAliveReplies === 6, 'dedicated corrections did not reach heartbeat');
      assert.deepEqual(received.slice(beforeGear).map(body => body[0]), [0x1c]);
      assert.equal(await gear('Head').textContent(), 'Head: 1 item, with components');
      assert.equal(await gear('Head').evaluate(node => getComputedStyle(node).color), headTextColor,
        'read-only inventory must not apply item dye to the panel');
      assert.equal(await gear('Chest').textContent(), 'Chest: empty');
      assert.equal(await gear('Offhand').textContent(), 'Offhand: 1 item, with components');
      assert.equal(await row(1).textContent(), 'Slot 1: 3 items');
      assert.equal(await row(1).getAttribute('aria-current'), 'true');
      assert.match(await panel.locator('output').textContent(),
        /revision 3 · 5 occupied slots · 3 with components · 12 items · cursor 1/);
      peer.sendPlay(playerSlot(40, empty));
      peer.keepAlive();
      await until(() => peer.keepAliveReplies === 7, 'authoritative offhand clear did not reach heartbeat');
      assert.equal(await gear('Offhand').textContent(), 'Offhand: empty');
      assert.match(await panel.locator('output').textContent(),
        /revision 3 · 4 occupied slots · 2 with components · 11 items · cursor 1/);
      assert.doesNotMatch(await panel.textContent(), /1274|982|959|[Bb]02[Ee]26|11546150|X/);
      assert.deepEqual(received.slice(beforeGear).map(body => body[0]), [0x1c, 0x1c]);
      const beforePotion = received.length;
      peer.sendPlay(playerSlot(8, healing));
      peer.keepAlive();
      await until(() => peer.keepAliveReplies === 8, 'Healing potion correction did not reach heartbeat');
      assert.equal(await row(9).textContent(), 'Slot 9: 1 item, with components');
      assert.equal(await row(1).getAttribute('aria-current'), 'true');
      assert.match(await panel.locator('output').textContent(),
        /revision 3 · 5 occupied slots · 3 with components · 12 items · cursor 1/);
      assert.doesNotMatch(await panel.textContent(), /[Hh]ealing|1150/);
      assert.deepEqual(received.slice(beforePotion).map(body => body[0]), [0x1c]);
      await page.keyboard.down('w');
      try { await until(() => peer.movement.length, 'read-only mode must preserve movement'); }
      finally { await page.keyboard.up('w'); }
      socket.close(1000, 'read-only fixture complete');
      assert.deepEqual(await settle(), { ok: 'Synthetic direct EaglerX interactive session completed' });
      assert.equal(await panel.count(), 0);
    }
    assert.deepEqual(errors, []);
    await page.close();
  }
  console.log('Chromium: read-only hotbar lists exact per-slot counts and component flags, refreshes same-total reorders, blocks hotkey writes, accepts retained enchantment, stored-enchantment, repair-cost, potion, and dyed-leather patches, shows armor/offhand corrections, and rejects malformed snapshots.');
} finally {
  await browser?.close();
  for (const socket of relay.clients) socket.terminate();
  await new Promise(resolve => relay.close(resolve));
  await new Promise(resolve => site.close(resolve));
}
