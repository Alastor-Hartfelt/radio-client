// Packaged Chromium and exact synthetic EaglerX v5/776 item take notices.
// The opt-in animation is a proxy, not an inventory transfer or item removal.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { setTimeout as delay } from 'node:timers/promises';
import { chromium } from 'playwright';
import { PNG } from 'pngjs';
import { WebSocketServer } from 'ws';
import {
  createDirectInteractivePeer, directInteractiveUsername, expectedDirectInteractiveTrace,
} from './direct-interactive-peer.mjs';

const host = '127.0.0.1';
const path = '/fixture-item-take';
const item = 42, collector = 43;
const startX = 7.4, collectorX = 9;
const width = 720, height = 470;
const files = new Map([
  ['/pkg/radio_rust_web.js', 'text/javascript'],
  ['/pkg/radio_rust_web_bg.wasm', 'application/wasm'],
]);
const site = createServer(async ({ url }, response) => {
  if (url === '/') return response.writeHead(200, { 'Content-Type': 'text/html' }).end(
    `<!doctype html><style>body{margin:0}#status{height:32px;margin:0}canvas{display:block;width:${width}px;height:${height - 32}px}</style>` +
    '<p id="status"></p><canvas id="game" tabindex="0"></canvas>',
  );
  if (!files.has(url)) return response.writeHead(404).end();
  try {
    const bytes = await readFile(new URL('../site' + url, import.meta.url));
    response.writeHead(200, { 'Content-Type': files.get(url) }).end(bytes);
  } catch {
    response.writeHead(500).end();
  }
});

const relay = new WebSocketServer({ noServer: true, maxPayload: 4096 });
const errors = [];
let fixture;
site.on('upgrade', (req, socket, head) => {
  if (fixture || req.url !== path || req.headers.origin !== `http://${host}:${site.address().port}`) return socket.destroy();
  relay.handleUpgrade(req, socket, head, ws => relay.emit('connection', ws));
});
relay.on('connection', socket => {
  const peer = createDirectInteractivePeer({ send: body => socket.send(body) });
  const closed = new Promise(resolve => socket.once('close', resolve));
  const inbound = [];
  fixture = { peer, socket, closed, inbound };
  socket.on('error', error => errors.push(error.message));
  socket.on('message', (body, binary) => {
    try {
      assert.ok(inbound.length < 64);
      inbound.push(Buffer.from(body));
      peer.receive(body, binary);
    } catch (error) {
      errors.push(error.message);
      socket.close(1002, 'unexpected fixture packet');
    }
  });
});

function spawn(id, kind, x, uuidByte) {
  const position = Buffer.alloc(24);
  [x, 1, 9.25].forEach((value, axis) => position.writeDoubleBE(value, axis * 8));
  return Buffer.concat([
    Buffer.from([1, id]), Buffer.alloc(16, uuidByte), Buffer.from([kind]), position, Buffer.alloc(5),
  ]);
}
const take = (source, target) => Buffer.from([0x7c, source, target, 1]);
const remove = id => Buffer.from([0x4d, 1, id]);

async function until(check, label, ms = 4000) {
  const end = performance.now() + ms;
  for (;;) {
    assert.deepEqual(errors, []);
    const value = await check();
    if (value) return value;
    if (performance.now() >= end) assert.fail(label);
    await delay(6);
  }
}

async function bounded(promise, label) {
  const abort = new AbortController();
  try {
    return await Promise.race([promise, delay(4500, null, { signal: abort.signal }).then(() => assert.fail(label))]);
  } finally { abort.abort(); }
}

function masks(image, firstRow = 32) {
  let gold = 0, goldX = 0, pink = 0, grass = 0;
  for (let y = firstRow; y < image.height; y++) {
    for (let x = 0; x < image.width; x++) {
      const [r, g, b] = image.data.subarray((y * image.width + x) * 4, (y * image.width + x) * 4 + 3);
      if (r > 130 && r > g + 20 && g > b + 22) { ++gold; goldX += x; }
      if (r > g + 26 && b > g + 20) ++pink;
      if (g > r + 15 && g > b + 10) ++grass;
    }
  }
  return { gold, goldX: gold ? goldX / gold : NaN, pink, grass };
}

function sameSize(reference, sample) {
  assert.deepEqual([sample.width, sample.height], [reference.width, reference.height], 'canvas crop geometry changed');
}

function differs(reference, sample, i) {
  return [0, 1, 2, 3].some(channel => reference.data[i + channel] !== sample.data[i + channel]);
}

function itemPixels(pigOnly, withItem) {
  sameSize(pigOnly, withItem);
  const offsets = [];
  let x = 0;
  for (let i = 0; i < withItem.data.length; i += 4) {
    const r = withItem.data[i], g = withItem.data[i + 1], b = withItem.data[i + 2];
    if (r > 130 && r > g + 20 && g > b + 22 && differs(pigOnly, withItem, i)) {
      offsets.push(i);
      x += (i / 4) % withItem.width;
    }
  }
  return { offsets, x: offsets.length ? x / offsets.length : NaN };
}

function cropDiff(pigOnly, screenshot, itemOffsets) {
  sameSize(pigOnly, screenshot);
  let pixels = 0;
  for (let i = 0; i < screenshot.data.length; i += 4) pixels += Number(differs(pigOnly, screenshot, i));
  return {
    pixels,
    footprint: itemOffsets.filter(i => differs(pigOnly, screenshot, i)).length,
    ...masks(screenshot, 0),
  };
}

await new Promise((resolve, reject) => {
  site.once('error', reject);
  site.listen(0, host, resolve);
});
const origin = `http://${host}:${site.address().port}`;
const endpoint = origin.replace(/^http:/, 'ws:') + path;
let browser, cdp;
try {
  browser = await chromium.launch({
    args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'],
  });
  const page = await browser.newPage({ viewport: { width, height } });
  const sockets = [];
  page.on('pageerror', error => errors.push(error.message));
  page.on('websocket', ws => sockets.push(ws.url()));
  await page.route('**/*', request => {
    const url = new URL(request.request().url());
    if ((url.origin === origin && (url.pathname === '/' || files.has(url.pathname))) || url.href === endpoint)
      return request.continue();
    errors.push('unexpected resource request');
    return request.abort();
  });
  await page.addInitScript(() => {
    const prototype = WebGL2RenderingContext.prototype;
    const drawArrays = prototype.drawArrays;
    const records = [];
    let armed = false;
    let draws = 0;
    window.pickupDrawProbe = {
      arm() {
        records.length = 0;
        armed = true;
        return draws;
      },
      stop() {
        armed = false;
        return { draws, records: records.slice() };
      },
      samples: () => records.slice(),
    };
    prototype.drawArrays = function (...args) {
      const result = drawArrays.apply(this, args);
      if (this.canvas.id !== 'game') return result;
      ++draws;
      if (!armed || records.length >= 8) return result;
      const w = this.drawingBufferWidth;
      const h = this.drawingBufferHeight;
      if (!w || !h || w * h > 720 * 470) return result;
      // Read while the default framebuffer still owns this submission, before
      // Chromium can discard it. No extra draw, persistent buffer, or GPU option.
      const rgba = new Uint8Array(w * h * 4);
      this.readPixels(0, 0, w, h, this.RGBA, this.UNSIGNED_BYTE, rgba);
      let gold = 0, pink = 0, grass = 0, nonOpaque = 0;
      for (let i = 0; i < rgba.length; i += 4) {
        const r = rgba[i], g = rgba[i + 1], b = rgba[i + 2];
        if (r > 130 && r > g + 20 && g > b + 22) ++gold;
        if (r > g + 26 && b > g + 20) ++pink;
        if (g > r + 15 && g > b + 10) ++grass;
        if (rgba[i + 3] !== 255) ++nonOpaque;
      }
      records.push({ draw: draws, submittedVertices: args[2], w, h, gold, pink, grass, nonOpaque,
        previousDomFrame: this.canvas.dataset.frame, previousDomEntities: this.canvas.dataset.entities });
      return result;
    };
  });
  await page.goto(origin);
  await page.evaluate(async ({ endpoint, username }) => {
    const wasm = await import('/pkg/radio_rust_web.js');
    await wasm.default();
    globalThis.pickupDone = wasm.probe_eagler_local_pickup(endpoint, username)
      .then(ok => ({ ok }), error => ({ error: String(error) }));
  }, { endpoint, username: directInteractiveUsername });
  await until(() => fixture?.peer.keepAliveReplies === 1, 'exact Play bootstrap and initial terrain');
  const { peer, socket, inbound, closed } = fixture;
  assert.equal(peer.chunkAcks, 1);
  assert.deepEqual(peer.trace, expectedDirectInteractiveTrace());
  const canvas = page.locator('#game');
  await page.waitForFunction(() => document.querySelector('#game').dataset.terrainSource === 'synthetic-network',
    null, { timeout: 4000 });
  assert.equal(await page.locator('#status').getAttribute('data-renderer'), 'webgl2');
  const builds = await canvas.getAttribute('data-terrain-column-builds');
  const canvasImage = async () => PNG.sync.read(await canvas.screenshot());
  peer.sendPlay(spawn(collector, 100, collectorX, 0x55)); // known remote pig preview proxy.
  await page.waitForFunction(() => document.querySelector('#game').dataset.entities === '1', null, { timeout: 4000 });
  const pigOnly = await until(async () => {
    const image = await canvasImage();
    const { pink, grass } = masks(image, 0);
    return pink > 100 && grass > 100 ? image : null;
  }, 'pig-only canvas baseline has to contain actual collector and terrain pixels');
  const referenceCamera = await canvas.getAttribute('data-camera');
  peer.sendPlay(spawn(item, 71, startX, 0x44)); // minecraft:item, gold preview proxy.
  await page.waitForFunction(() => document.querySelector('#game').dataset.entities === '2', null, { timeout: 4000 });
  const baseline = masks(PNG.sync.read(await page.screenshot()));
  assert.ok(baseline.pink > 100 && baseline.grass > 100 && baseline.gold > 40,
    'actual baseline gold item, pig and terrain pixels: ' + JSON.stringify(baseline));
  const activity = () => canvas.getAttribute('data-entity-pickup-id');
  assert.equal(Number(await canvas.getAttribute('data-entity-lead-x')), startX);

  await page.evaluate(() => {
    globalThis.pickupTrace = [];
    const el = document.querySelector('#game');
    new MutationObserver(() => {
      const data = el.dataset;
      pickupTrace.push({ id: data.entityPickupId || '', x: Number(data.entityRenderX), time: performance.now() });
    }).observe(el, { attributes: true, attributeFilter: ['data-entity-pickup-id', 'data-entity-render-x'] });
  });
  const trace = () => page.evaluate(() => globalThis.pickupTrace.slice());
  const barrierStart = inbound.length;
  peer.sendPlay(take(item, 57)); // Unknown remote collector.
  peer.sendPlay(take(item, 23)); // Local player has no visible remote proxy.
  peer.keepAlive();
  await until(() => peer.keepAliveReplies === 2, 'inert notices must not block the keepalive');
  await delay(325);
  assert.ok((await trace()).every(record => record.id === ''), 'ineligible notices never activate a pulse');
  assert.deepEqual(inbound.slice(barrierStart).map(packet => packet[0]), [0x1c]);

  cdp = await page.context().newCDPSession(page);
  const captures = [];
  cdp.on('Page.screencastFrame', ({ data, sessionId }) => {
    captures.push({ data, when: performance.now() });
    if (captures.length > 60) captures.shift();
    cdp.send('Page.screencastFrameAck', { sessionId }).catch(() => {});
  });
  await cdp.send('Page.startScreencast', { format: 'png', maxWidth: width, maxHeight: height, everyNthFrame: 1 });
  function compositorFrameSince(start, predicate) {
    return captures.find(frame => {
      if (frame.when < start) return false;
      frame.pixels ??= masks(PNG.sync.read(Buffer.from(frame.data, 'base64')));
      return predicate(frame.pixels);
    });
  }
  const first = performance.now();
  const marked = inbound.length;
  peer.sendPlay(take(item, collector));
  peer.keepAlive();
  const moved = await until(() => compositorFrameSince(first,
    ({ gold, goldX, pink }) => gold > 30 && goldX > baseline.goldX + 15 && pink > 100),
  'actual gold item pixels never moved toward the collector', 1000);
  await until(() => peer.keepAliveReplies === 3, 'valid visual notice must leave signed heartbeat active');
  assert.deepEqual(inbound.slice(marked).map(packet => packet[0]), [0x1c]);
  await until(async () => {
    const records = await trace();
    return records.some(record => record.id === '42' && record.x > startX + 0.05 && record.x < collectorX + 0.001)
      && records.at(-1)?.id === '' && records.at(-1)?.x === startX;
  }, 'visual-only travel should expire to its authoritative source pose');
  const frames = await trace();
  const active = frames.filter(record => record.id === '42');
  assert.ok(active.every(record => record.x >= startX && record.x <= collectorX + 0.001), 'no extrapolation');
  assert.ok(active.at(-1).time - active[0].time < 450, 'visual notice lifetime is bounded');
  assert.equal(await activity() ?? '', '');
  assert.equal(await canvas.getAttribute('data-entities'), '2', 'receipt does not despawn the item');
  assert.equal(Number(await canvas.getAttribute('data-entity-lead-x')), startX);
  assert.equal(await canvas.getAttribute('data-terrain-column-builds'), builds);
  const restored = masks(PNG.sync.read(await page.screenshot()));
  assert.ok(Math.abs(restored.goldX - baseline.goldX) < 2, 'authoritative item pixels restored');

  // Replace the collector's UUID during another pulse. The new lifetime must
  // not inherit a prior visual target, but the independent item still exists.
  // The visual reducer has a 600 ms notice cooldown independent of expiry.
  await delay(Math.max(0, first + 650 - performance.now()));
  const repeatStart = performance.now();
  peer.sendPlay(take(item, collector));
  await until(async () => (await activity()) === '42', 'second pulse was never submitted', 500);
  const replacementStarted = performance.now();
  peer.sendPlay(remove(collector));
  peer.sendPlay(spawn(collector, 100, collectorX, 0x66));
  await until(async () => (await activity() ?? '') === '' && (await canvas.getAttribute('data-entities')) === '2',
    'replaced collector lifetime did not cancel pickup');
  assert.ok(performance.now() - repeatStart < 275, 'replacement canceled before natural expiry');
  assert.equal(Number(await canvas.getAttribute('data-entity-render-x')), startX);
  const beforeRemoval = await until(() => compositorFrameSince(replacementStarted,
    ({ gold, goldX, pink, grass }) => gold > 30 && Math.abs(goldX - baseline.goldX) < 2 && pink > 100 && grass > 100),
  'item must still be visibly gold after the collector was replaced');
  const readDom = () => canvas.evaluate(el => {
    const { frame, entities, entityRenderX, entityLeadX, vertices, terrainRevision, terrainColumnBuilds } = el.dataset;
    return { frame: Number(frame), entities: Number(entities), x: Number(entityRenderX), leadX: Number(entityLeadX), vertices: Number(vertices),
      terrainRevision, terrainColumnBuilds };
  });
  const footprint = await until(async () => {
    const found = itemPixels(pigOnly, await canvasImage());
    return found.offsets.length > 30 && found.x < pigOnly.width / 2 && found;
  }, 'the pre-removal canvas must visibly differ from pig-only at the actual item location');
  assert.equal(await canvas.getAttribute('data-camera'), referenceCamera);
  const beforeDom = await readDom();
  assert.equal(beforeDom.entities, 2);
  assert.equal(beforeDom.x, startX);
  const beforeDraw = await page.evaluate(() => window.pickupDrawProbe.arm());
  const itemRemovalStarted = performance.now();
  peer.sendPlay(remove(item));
  let removed;
  let afterDom;
  let drawFacts;
  let afterCrop;
  let failure;
  const itemProxyVertices = 72; // Two cuboids, six faces with six vertices each.
  try {
    await page.waitForFunction(() => document.querySelector('#game').dataset.entities === '1', null, { timeout: 4000 });
    afterDom = await readDom();
    assert.ok(afterDom.frame > beforeDom.frame, 'removal advances rendered frame');
    assert.equal(afterDom.x, collectorX, 'remaining rendered proxy is the collector');
    assert.equal(afterDom.leadX, collectorX, 'remaining authoritative proxy is the collector');
    assert.equal(afterDom.vertices, beforeDom.vertices - itemProxyVertices, 'only item proxy mesh was removed');
    assert.equal(afterDom.terrainColumnBuilds, builds);
    removed = await until(async () => {
      const samples = await page.evaluate(() => window.pickupDrawProbe.samples());
      return samples.find(frame => frame.draw > beforeDraw && frame.submittedVertices === afterDom.vertices &&
        frame.gold === 0 && frame.pink > 100 && frame.grass > 100 && frame.nonOpaque === 0);
    }, 'removal never drew a nonblank framebuffer with zero item pixels');
  } catch (error) {
    failure = error;
  } finally {
    drawFacts = await page.evaluate(() => window.pickupDrawProbe.stop());
  }
  if (!failure) {
    try {
      assert.equal(await canvas.getAttribute('data-camera'), referenceCamera);
      await until(async () => {
        afterCrop = cropDiff(pigOnly, await canvasImage(), footprint.offsets);
        return afterCrop.pixels === 0 && afterCrop.footprint === 0 && afterCrop.pink > 100 && afterCrop.grass > 100;
      }, 'after removal the real canvas image must exactly recover the same-camera pig-only baseline');
    } catch (error) {
      failure = error;
    }
  }
  // The screencast can suppress a final static frame. Report it separately
  // from the actual framebuffer and independently compared canvas crop.
  for (const frame of captures) {
    if (frame.when >= itemRemovalStarted)
      frame.pixels ??= masks(PNG.sync.read(Buffer.from(frame.data, 'base64')));
  }
  const compositorAfter = captures.filter(frame => frame.when >= itemRemovalStarted).map(frame => frame.pixels);
  const screenAfter = masks(PNG.sync.read(await page.screenshot()));
  const removalProof = {
    beforeDom, afterDom: afterDom ?? await readDom(), beforeDraw, drawFacts,
    oldCompositor: beforeRemoval.pixels,
    pigOnly: masks(pigOnly, 0),
    itemFootprint: { pixels: footprint.offsets.length, x: footprint.x },
    afterCrop,
    compositor: {
      frames: compositorAfter.length, masks: compositorAfter,
      minGold: compositorAfter.length ? Math.min(...compositorAfter.map(frame => frame.gold)) : null,
      zeroBroadGold: compositorAfter.some(({ gold, pink, grass }) => gold === 0 && pink > 100 && grass > 100),
    },
    screenAfter,
  };
  if (failure) throw new Error('Item removal proof failed: ' + JSON.stringify(removalProof), { cause: failure });
  assert.ok(removed, 'requires true framebuffer pixels from explicit removal');
  console.log('Removal framebuffer and Chromium compositor observations:', JSON.stringify(removalProof));

  // Preserve normal control and the public fixture's ordinary clean close.
  await canvas.focus();
  await page.keyboard.down('w');
  try { await until(() => peer.movement.length, 'loaded terrain did not respond to trusted W'); }
  finally { await page.keyboard.up('w'); }
  socket.close(1000, 'pickup fixture complete');
  assert.equal(await bounded(closed, 'Direct loopback failed to close'), 1000);
  assert.deepEqual(await bounded(page.evaluate(() => globalThis.pickupDone), 'pickup probe failed to settle'),
    { ok: 'Synthetic direct EaglerX interactive session completed' });
  assert.deepEqual(sockets, [endpoint]);
  assert.deepEqual(errors, []);
  console.log('Chromium/WebGL2: exact Take Item notice traveled in actual proxy pixels, expired without local despawn, ignored missing/local collector, canceled on lifetime replacement, and only explicit removal removed the item.', {
    goldShiftPixels: Math.round(moved.pixels.goldX - baseline.goldX),
  });
} finally {
  if (cdp) await cdp.send('Page.stopScreencast').catch(() => {});
  await browser?.close();
  for (const socket of relay.clients) socket.terminate();
  await new Promise(resolve => relay.close(resolve));
  await new Promise(resolve => site.close(resolve));
}
