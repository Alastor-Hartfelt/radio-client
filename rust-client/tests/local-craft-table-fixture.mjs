// Real packaged scoped page, synthetic Direct EaglerX v5 / Java 26.2 (776) only.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { setTimeout as delay } from 'node:timers/promises';
import { chromium } from 'playwright';
import { PNG } from 'pngjs';
import { WebSocketServer } from 'ws';
import { createDirectInteractivePeer, expectedDirectInteractiveTrace } from './direct-interactive-peer.mjs';

const host = '127.0.0.1';
const html = '/local-craft.html';
const upgrade = '/local-direct-craft';
const unsolicited = process.argv.includes('--unsolicited');
const idArg = process.argv.find(value => value.startsWith('--menu-id='));
const menuId = idArg ? Number(idArg.slice('--menu-id='.length)) : 2;
assert.ok([1, 2, 100].includes(menuId), 'test only the two stock boundaries and legacy menu ID');
const wrongArg = process.argv.find(value => value.startsWith('--wrong-contents='));
const wrongContents = wrongArg?.slice('--wrong-contents='.length);
assert.ok([undefined, 'before', 'after'].includes(wrongContents));
const duplicateScreen = process.argv.includes('--duplicate-screen');
const closeMode = process.argv.find(value => value.startsWith('--close='))?.slice('--close='.length);
assert.ok([undefined, 'ready', 'confirmed', 'no-fresh-motion', 'foreign', 'external-focus', 'bundled-proof'].includes(closeMode));
assert.ok([unsolicited, Boolean(wrongContents), duplicateScreen, Boolean(closeMode)].filter(Boolean).length <= 1,
  'choose one independent scenario');
const failsProof = unsolicited || Boolean(wrongContents) || duplicateScreen ||
  (Boolean(closeMode) && closeMode !== 'confirmed');
const wrongId = menuId === 2 ? 3 : 2;
const mime = new Map([
  [html, 'text/html'],
  ['/local-craft.js', 'text/javascript'],
  ['/pkg/radio_rust_web.js', 'text/javascript'],
  ['/pkg/radio_rust_web_bg.wasm', 'application/wasm'],
]);
const craftingTable = [8, 2, 8];
const stockCraftingTableRaw = Buffer.from([0xbe, 0x29]);
// All three watched stock IDs are one-byte VarInts, but the observed
// container byte must be the exact server assignment, never legacy 2 by default.
const expectedFill = Buffer.from([0x27, menuId, 7, 0]);
const expectedPickup = Buffer.from('1202020000000002000000000500013f040000', 'hex');
expectedPickup[1] = menuId;
const empty = Buffer.from([0]);
const log = count => Buffer.from([count, 0xa1, 0x01, 0, 0]);
const oak = count => Buffer.from([count, 0x3f, 0, 0]);

function pos([x, y, z]) {
  const result = Buffer.alloc(8);
  result.writeBigUInt64BE((BigInt(x) << 38n) | (BigInt(z) << 12n) | BigInt(y));
  return result;
}
function snapshot(rev, phase, container = menuId) {
  const slots = Array.from({ length: 46 }, (_, id) => {
    if (phase === 'filled' && id === 0) return oak(4);
    if (phase === 'filled' && id === 5) return log(1);
    if (id === 10) return log(phase === 'initial' ? 2 : 1);
    return empty;
  });
  return Buffer.concat([Buffer.from([0x12, container, rev, slots.length]), ...slots, phase === 'taken' ? oak(4) : empty]);
}
function terrainColumn() {
  const packed = Buffer.alloc(2048);
  for (let z = 0; z < 16; ++z) packed.writeBigUInt64BE(0x1111111111111111n, z * 8);
  packed.writeBigUInt64BE((2n << 32n) | (2n << 40n), (16 + 8) * 8);
  // Raw stock table above its stone support, stone in the alternate lane.
  packed.writeBigUInt64BE((3n << 32n) | (2n << 40n), (2 * 16 + 8) * 8);
  const counts = Buffer.alloc(4);
  counts.writeUInt16BE(260);
  const section = Buffer.concat([counts, Buffer.from([4, 4, 0, 9, 1]), stockCraftingTableRaw, packed, Buffer.alloc(2)]);
  return Buffer.concat([
    Buffer.from([0x2d]), Buffer.alloc(9), Buffer.from([0x80 | (section.length & 127), section.length >>> 7]),
    section, Buffer.alloc(7),
  ]);
}
function verifyTableUse(message) {
  assert.equal(message.length, 26, 'exact unframed Use Item On');
  assert.deepEqual(message.subarray(0, 11),
    Buffer.concat([Buffer.from([0x42, 0]), pos(craftingTable), Buffer.from([3])]),
    'main hand and exact south face of the verified table');
  for (const [i, value] of [0.5, 0.62, 1].entries())
    assert.ok(Math.abs(message.readFloatBE(11 + i * 4) - value) < 0.008, 'exact relative hit cursor');
  assert.deepEqual(message.subarray(23), Buffer.from([0, 0, 1]), 'outside both block and world border, exact first sequence');
}

const failures = [];
const assets = [];
const site = createServer(async ({ url }, reply) => {
  if (!mime.has(url)) return reply.writeHead(404).end();
  assets.push(url);
  try {
    const bytes = await readFile(new URL('../site' + url, import.meta.url));
    reply.writeHead(200, { 'Content-Type': mime.get(url) }).end(bytes);
  } catch { reply.writeHead(500).end(); }
});
const relay = new WebSocketServer({ noServer: true, maxPayload: 4096 });
let session;
site.on('upgrade', (request, socket, head) => {
  if (session || request.url !== upgrade || request.headers.origin !== origin) { socket.destroy(); return; }
  relay.handleUpgrade(request, socket, head, ws => relay.emit('connection', ws));
});
relay.on('connection', socket => {
  const requests = [];
  let expected = null;
  const raw = [];
  const peer = createDirectInteractivePeer({
    send: bytes => socket.send(bytes),
    column: terrainColumn,
    validateMovement: ({ x, y, z }) => Math.abs(x - 8.5) < 0.02 && Math.abs(y - 1) < 0.001 &&
      z >= 9.29 && z < 12.01,
    onPlayMessage(message) {
      assert.ok(expected, 'unexpected block, swing, or menu action while unarmed');
      if (expected === 'table') verifyTableUse(message);
      else assert.deepEqual(message, expected === 'fill' ? expectedFill : expectedPickup, 'exact fixture crafting request');
      requests.push(expected);
      expected = null;
      return true;
    },
  });
  session = {
    peer, socket, raw, requests,
    expect(next) { assert.equal(expected, null); expected = next; },
    table(present) {
      peer.sendPlay(Buffer.concat([Buffer.from([8]), pos(craftingTable), present ? stockCraftingTableRaw : empty]));
    },
    openScreen() { peer.sendPlay(Buffer.from([0x3b, menuId, 12, 8, 0, 0])); },
  };
  socket.on('message', (bytes, binary) => {
    try {
      assert.ok(raw.length < 100, 'too many fixture packets');
      raw.push(Buffer.from(bytes));
      peer.receive(bytes, binary);
    } catch (error) { failures.push(error.message); socket.close(1002, 'invalid fixture traffic'); }
  });
  socket.on('error', error => failures.push(error.message));
  socket.once('close', (code, reason) => {
    try { peer.observeClose(code, reason); }
    catch (error) { failures.push(error.message); }
  });
});
async function until(check, label) {
  const deadline = performance.now() + 4500;
  do {
    assert.deepEqual(failures, [], label);
    if (await check()) return;
    await delay(12);
  } while (performance.now() < deadline);
  assert.deepEqual(failures, [], label);
  assert.fail(label);
}

await new Promise((resolve, reject) => { site.once('error', reject); site.listen(0, host, resolve); });
const origin = `http://${host}:${site.address().port}`;
const endpoint = origin.replace(/^http:/, 'ws:') + upgrade;
let browser;
try {
  browser = await chromium.launch({
    args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'],
  });
  const context = await browser.newContext({ viewport: { width: 1000, height: 850 } });
  const sockets = [];
  await context.routeWebSocket('**/*', route => {
    sockets.push(route.url());
    if (route.url() === endpoint) route.connectToServer();
    else { failures.push('unexpected endpoint'); route.close(); }
  });
  await context.route('**/*', route => {
    const url = new URL(route.request().url());
    if (url.origin === origin && mime.has(url.pathname)) return route.continue();
    failures.push('unexpected asset request');
    return route.abort();
  });
  const page = await context.newPage();
  page.on('pageerror', error => failures.push(error.message));
  const response = await page.goto(origin + html);
  assert.equal(response.status(), 200, 'packaged Local Craft page missing');
  const join = page.locator('#local-join');
  const status = page.locator('#local-session-status');
  const canvas = page.locator('#game');
  const panel = page.locator('#fixture-craft');
  const fillButton = page.locator('#fixture-craft-request');
  const pickup = page.locator('#fixture-craft-pickup');
  const result = page.locator('#fixture-craft-result');
  const cursor = page.locator('#fixture-craft-cursor');

  await until(async () => await status.getAttribute('data-state') === 'idle' && await join.isEnabled(), 'Local Craft page not ready');
  await join.dispatchEvent('click');
  assert.deepEqual(sockets, []);
  assert.equal(assets.some(asset => asset.startsWith('/pkg/')), false, 'no Wasm before trusted Join');
  await join.click();
  await until(async () => session?.peer.keepAliveReplies === 1 && session.peer.chunkAcks === 1 &&
    await status.getAttribute('data-state') === 'active' && await canvas.getAttribute('data-fixture-render-active') === 'true',
  'trusted Local Craft Join did not reach expected Play terrain');
  assert.deepEqual(session.peer.trace, expectedDirectInteractiveTrace());

  async function fence({ earlierMotion = false } = {}) {
    const count = session.peer.keepAliveReplies + 1;
    const marker = session.raw.length;
    session.peer.keepAlive();
    await until(() => session.peer.keepAliveReplies === count, 'signed fixture Play heartbeat missing');
    assert.deepEqual(session.raw.slice(marker).map(packet => packet[0]).filter(id => !earlierMotion || id !== 0x1f), [0x1c]);
  }
  async function aim(x) {
    const echoes = session.peer.teleportAcks + 1;
    session.peer.sendTeleport({ position: [x, 1, 12], yaw: 180, pitch: 0 });
    await until(async () => session.peer.teleportAcks === echoes &&
      Math.abs(Number((await canvas.getAttribute('data-camera'))?.split(',')[0]) - x) < 0.001,
    'camera did not reach exact controlled aim lane');
  }
  async function assertNoCraft() {
    assert.equal(await result.isHidden(), true);
    assert.equal(await cursor.isHidden(), true);
    assert.equal(await fillButton.count() === 0 || await fillButton.isDisabled(), true);
    assert.equal(await pickup.count() === 0 || await pickup.isDisabled(), true);
  }
  const state = name => until(async () => await panel.getAttribute('data-state') === name, `missing resulting fixture menu state ${name}`);
  const focused = locator => locator.evaluate(element => document.hasFocus() && document.activeElement === element);
  const floorZ = async () => Number((await canvas.getAttribute('data-camera'))?.split(';')[0].split(',')[2]);
  async function inputFrames() {
    const done = await page.evaluate(() => new Promise(resolve => {
      let frame;
      let remaining = 6;
      const timeout = setTimeout(() => { cancelAnimationFrame(frame); resolve(false); }, 2000);
      const tick = () => {
        if (--remaining === 0) { clearTimeout(timeout); resolve(true); }
        else frame = requestAnimationFrame(tick);
      };
      frame = requestAnimationFrame(tick);
    }));
    assert.ok(done, 'real browser input frames did not run');
  }
  async function testClose({ wasConfirmed, fresh, externalFocus = false }) {
    // Only an actual server Close may retire the authoritative controls.
    // Keep a reference to an old DOM owner to probe stale callbacks.
    const oldButton = await fillButton.elementHandle();
    assert.ok(oldButton);
    if (wasConfirmed) await canvas.focus();
    else {
      await fillButton.focus();
      assert.equal(await focused(fillButton), true, 'confirm real panel focus before authoritative retirement');
      await panel.dispatchEvent('close');
      await page.keyboard.press('Escape');
      await fence();
      await state('ready');
      assert.equal(await focused(fillButton), true, 'forged DOM close and Escape cannot retire the server menu');
    }

    let expectedFocus = canvas;
    if (externalFocus) {
      // The packaged page has no other enabled controls mid-session. Mount
      // an ordinary test button outside Rust's owner and use a native click.
      await page.evaluate(() => {
        const button = document.createElement('button');
        button.id = 'fixture-outside-craft';
        button.textContent = 'Unrelated local focus control';
        document.body.append(button);
      });
      expectedFocus = page.locator('#fixture-outside-craft');
      await expectedFocus.click();
      assert.equal(await focused(expectedFocus), true, 'trusted click did not focus the outside control');
    }
    const initialMotion = session.peer.movement.length;
    await page.keyboard.down('w');
    try {
      if (wasConfirmed) {
        await until(() => session.peer.movement.slice(initialMotion).some(pose => pose.z < 11.94),
          'trusted W did not demonstrate pre-close movement');
      } else {
        await inputFrames();
        await fence();
        assert.equal(session.peer.movement.length, initialMotion, 'panel-focused W must not drive the canvas');
      }
      session.peer.sendPlay(Buffer.from([0x11, menuId]));
      await until(async () => await panel.count() === 0 && await focused(expectedFocus), 'exact Close must retire its panel without stealing outside focus');
      await inputFrames();
      await fence({ earlierMotion: wasConfirmed });
      const settledPose = await floorZ();
      const marker = session.peer.movement.length;
      await expectedFocus.evaluate(element => element.addEventListener('keydown', event => {
        globalThis.afterMenuHeldRepeat = [event.code, event.isTrusted, event.repeat];
      }, { once: true, capture: true }));
      await page.keyboard.down('w'); // Native repeat, not release and new press.
      assert.deepEqual(await page.evaluate(() => afterMenuHeldRepeat), ['KeyW', true, true]);
      await inputFrames();
      await fence();
      assert.equal(session.peer.movement.length, marker, 'held key cannot replay after server Close');
      assert.equal(await floorZ(), settledPose, 'held key cannot move the visible camera after server Close');
    } finally { await page.keyboard.up('w'); }

    assert.equal(await oldButton.evaluate(element => {
      element.click();
      return element.isConnected;
    }), false, 'old control detached and unable to send');
    await oldButton.dispose();
    session.peer.sendPlay(snapshot(4, 'initial')); // Late assigned ID.
    session.peer.sendPlay(snapshot(5, 'taken', wrongId)); // Late forged proof on different ID.
    await fence();
    assert.equal(await panel.count(), 0, 'late Contents may not remount retired controls');
    assert.equal(await cursor.count(), 0, 'late Contents may not disclose stale carried proof');
    assert.equal(await focused(expectedFocus), true, 'retired panel cannot steal focus during late Contents');
    if (fresh) {
      if (externalFocus) await canvas.focus();
      const marker = session.peer.movement.length;
      const before = await floorZ();
      await page.keyboard.down('w');
      try {
        await until(() => session.peer.movement.slice(marker).some(pose => pose.z < before - 0.055),
          'fresh W did not move on the same socket after exact server Close');
      } finally { await page.keyboard.up('w'); }
    }
  }
  async function tablePixels() {
    const { data } = PNG.sync.read(await canvas.screenshot({ timeout: 3500 }));
    let orange = 0;
    for (let i = 0; i < data.length; i += 4) {
      const r = data[i], g = data[i + 1], b = data[i + 2];
      if (r > 110 && g > 52 && r > g * 1.32 && g > b * 1.65) ++orange;
    }
    return orange;
  }

  await aim(8.5);
  await until(async () => await tablePixels() > 500, 'raw stock table not visible in Chromium');
  await assertNoCraft();
  await canvas.click({ button: 'right' });
  await fence();
  assert.deepEqual(session.requests, [], 'no right-click without a server-confirmed empty hand');
  session.peer.sendPlay(Buffer.concat([Buffer.from([0x12, 0, 1, 46]), Buffer.alloc(47)]));
  await fence();

  if (unsolicited) {
    session.openScreen();
    session.peer.sendPlay(snapshot(1, 'initial'));
    await fence();
    await assertNoCraft();
    await canvas.click({ button: 'right' });
    await fence();
    assert.deepEqual(session.requests, [], 'early unsolicited screen cannot authorize a later request');
  } else {
    await aim(10.5);
    await canvas.click({ button: 'right' });
    await fence();
    assert.deepEqual(session.requests, []);

    await aim(8.5);
    await canvas.dispatchEvent('pointerdown', { button: 2, buttons: 2, pointerType: 'mouse', pointerId: 1 });
    await canvas.dispatchEvent('pointerup', { button: 2, buttons: 0, pointerType: 'mouse', pointerId: 1 });
    await canvas.dispatchEvent('click', { button: 2 });
    await canvas.click({ button: 'left' });
    await fence();
    assert.deepEqual(session.requests, [], 'scripted/right or trusted/left cannot open the table');

    session.table(false);
    await until(async () => await tablePixels() === 0, 'authoritative AIR did not remove the visible aim target');
    await canvas.click({ button: 'right' });
    await fence();
    assert.deepEqual(session.requests, [], 'trusted right click without a resident table cannot send');
    session.table(true);
    await until(async () => await tablePixels() > 500, 'authoritative raw table replacement did not render');

    session.expect('table');
    await canvas.click({ button: 'right' });
    await until(() => session.requests.length === 1, 'trusted exact right click did not acquire the table');
    await assertNoCraft();
    session.peer.sendPlay(Buffer.from([0x04, 1])); // Block-change ACK is not a menu.
    await fence();
    await assertNoCraft();
    await canvas.click({ button: 'right' });
    await fence();
    assert.deepEqual(session.requests, ['table'], 'repeated click and acknowledgment must not acquire twice');

    session.openScreen();
    await fence();
    await assertNoCraft(); // Open without contents is not a verified recipe/menu snapshot.
    if (wrongContents === 'before') {
      session.peer.sendPlay(snapshot(1, 'initial', wrongId));
      await fence();
      await assertNoCraft();
      session.peer.sendPlay(snapshot(2, 'initial'));
      await fence();
      await assertNoCraft();
      assert.deepEqual(session.requests, ['table'], 'wrong-ID contents must not later rearm even with valid assigned-menu contents');
    } else {
      session.peer.sendPlay(snapshot(1, 'initial'));
      await state('ready');
      if (closeMode === 'ready' || closeMode === 'external-focus') {
        await testClose({ wasConfirmed: false, fresh: true, externalFocus: closeMode === 'external-focus' });
        assert.deepEqual(session.requests, ['table']);
      } else if (closeMode === 'foreign') {
        await fillButton.focus();
        assert.equal(await focused(fillButton), true);
        session.peer.sendPlay(Buffer.from([0x11, wrongId]));
        await fence();
        await assertNoCraft();
        assert.equal(await panel.count(), 1, 'foreign Close cannot trigger authoritative retirement');
        assert.equal(await focused(canvas), false, 'foreign Close cannot steal focus to the canvas');
        session.peer.sendPlay(snapshot(2, 'initial'));
        await fence();
        await assertNoCraft();
        assert.deepEqual(session.requests, ['table']);
      } else if (duplicateScreen) {
        session.openScreen(); // Same exact valid ID is still a second authorization attempt.
        session.peer.sendPlay(snapshot(2, 'initial'));
        await fence();
        await assertNoCraft();
        assert.deepEqual(session.requests, ['table'], 'second Open Screen must not retain or rearm controls');
      } else {
        session.expect('fill');
        await fillButton.click();
        await until(() => session.requests.length === 2, 'trusted menu fill missing');
        await state('pending');
        session.peer.sendPlay(snapshot(2, 'filled'));
        await state('pickup-ready');
        assert.match(await result.textContent(), /item #63 × 4/);
        session.expect('pickup');
        await pickup.click();
        await until(() => session.requests.length === 3, 'trusted exact hashed pickup missing');
        await state('pickup-pending');
        assert.equal(await cursor.isHidden(), true);
        if (wrongContents === 'after') {
          // Correct item/count and newer revision, but not the bound menu.
          session.peer.sendPlay(snapshot(3, 'taken', wrongId));
          await fence();
          await assertNoCraft();
          session.peer.sendPlay(snapshot(4, 'taken'));
          await fence();
          await assertNoCraft();
        } else if (closeMode === 'bundled-proof') {
          await panel.evaluate(element => {
            globalThis.transientPickupProof = false;
            const observer = new MutationObserver(records => {
              if (element.dataset.state === 'pickup-confirmed' || records.some(record =>
                record.oldValue === 'pickup-confirmed' || [...record.addedNodes].some(node =>
                  node.textContent.includes('oak planks × 4')))) globalThis.transientPickupProof = true;
            });
            observer.observe(element, { subtree: true, childList: true, attributes: true, attributeOldValue: true });
          });
          const delimiter = Buffer.from([0]);
          session.peer.sendPlay(delimiter);
          session.peer.sendPlay(snapshot(3, 'taken'));
          session.peer.sendPlay(Buffer.from([0x11, menuId]));
          await inputFrames();
          await state('pickup-pending');
          assert.equal(await cursor.isHidden(), true);
          session.peer.sendPlay(delimiter);
          await until(async () => await panel.count() === 0, 'completed take+close bundle did not retire controls');
          assert.equal(await page.evaluate(() => transientPickupProof), false, 'bundle cannot publish transient pickup before its Close');
          await canvas.focus();
          await page.keyboard.down('w');
          try {
            await until(() => session.peer.movement.some(pose => pose.z < 11.94),
              'trusted fresh W did not reach same socket after a bundled Close');
          } finally { await page.keyboard.up('w'); }
        } else {
          session.peer.sendPlay(snapshot(3, 'taken'));
          await state('pickup-confirmed');
          assert.match(await cursor.textContent(), /oak planks × 4/);
          await fence();
          if (closeMode === 'confirmed' || closeMode === 'no-fresh-motion') {
            await testClose({ wasConfirmed: true, fresh: closeMode === 'confirmed' });
          }
        }
        assert.deepEqual(session.requests, ['table', 'fill', 'pickup']);
      }
    }
  }
  session.socket.close(1000, 'local craft fixture complete');
  await until(async () => session.peer.closed?.code === 1000 && await join.isEnabled() &&
    await status.getAttribute('data-state') === (failsProof ? 'error' : 'closed'), 'Local Craft did not classify clean transport vs complete evidence');
  assert.equal(await canvas.getAttribute('data-fixture-render-active'), 'false');
  assert.equal(await panel.count(), 0);
  assert.deepEqual(sockets, [endpoint]);
  assert.deepEqual(failures, []);
  const evidence = unsolicited ? 'unsolicited menu inert'
    : wrongContents ? `foreign contents cannot authorize ${wrongContents === 'before' ? 'fill' : 'pickup'}`
    : duplicateScreen ? 'duplicate Open Screen retires authorized controls'
    : closeMode ? `authoritative Close lifecycle (${closeMode})`
    : 'trusted acquisition, and exact server-confirmed recipe fill and pickup';
  console.log(`Packaged Local Craft menu ${menuId}: ${evidence}.`);
} finally {
  await browser?.close();
  for (const socket of relay.clients) socket.terminate();
  await new Promise(resolve => relay.close(resolve));
  await new Promise(resolve => site.close(resolve));
}
