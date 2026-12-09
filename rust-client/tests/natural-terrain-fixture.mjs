// Synthetic strict direct Play via the packaged Wasm and actual Chromium WebGL2.
// Never selects the placeholder probe and never contacts a live server.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { chromium } from 'playwright';
import { PNG } from 'pngjs';
import { WebSocketServer } from 'ws';
import {
  createNaturalTerrainPeer, naturalCamera, naturalTerrainPath, naturalTerrainUsername, oreTerrainPath, netherTerrainPath, masonryTerrainPath, woodTerrainPath, glassTerrainPath, leavesTerrainPath, plantsTerrainPath, waterTerrainPath,
} from './natural-terrain-peer.mjs';

const host = '127.0.0.1';
const routes = { natural: naturalTerrainPath, ore: oreTerrainPath, nether: netherTerrainPath,
  masonry: masonryTerrainPath, wood: woodTerrainPath, glass: glassTerrainPath, leaves: leavesTerrainPath, plants: plantsTerrainPath, water: waterTerrainPath };
const selected = Object.keys(routes).filter(key => process.argv.includes('--' + key));
assert.ok(selected.length <= 1);
const kind = selected[0] ?? 'natural';
const ore = kind === 'ore';
const nether = kind === 'nether';
const withWitness = kind === 'glass' || kind === 'leaves';
const plant = kind === 'plants';
const water = kind === 'water';
const nonblocking = plant || water;
const routePath = routes[kind];
const js = '/pkg/radio_rust_web.js';
const wasm = '/pkg/radio_rust_web_bg.wasm';
const site = createServer(async ({ url }, res) => {
  if (url === '/') return res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' })
    .end('<!doctype html><p id="status"></p><canvas id="game" tabindex="0" style="width:720px;height:400px"></canvas>');
  if (url !== js && url !== wasm) return res.writeHead(404).end();
  try {
    const bytes = await readFile(new URL('../site' + url, import.meta.url));
    res.writeHead(200, { 'Content-Type': url === js ? 'text/javascript' : 'application/wasm' }).end(bytes);
  } catch { res.writeHead(500).end(); }
});
const relay = new WebSocketServer({ noServer: true, maxPayload: 4096 });
const errors = [];
let socket;
let peer;
site.on('upgrade', (request, connection, head) => {
  if (socket || request.url !== routePath ||
      request.headers.origin !== `http://${host}:${site.address().port}`) return connection.destroy();
  relay.handleUpgrade(request, connection, head, ws => relay.emit('connection', ws));
});
relay.on('connection', ws => {
  socket = ws;
  peer = createNaturalTerrainPeer({ send: bytes => ws.send(bytes), kind });
  ws.on('error', error => errors.push(error.message));
  ws.on('message', (bytes, binary) => {
    try { peer.receive(bytes, binary); }
    catch (error) {
      errors.push(error.message);
      ws.close(1002, 'invalid natural fixture exchange');
    }
  });
  ws.once('close', (code, reason) => {
    try { peer.observeClose(code, reason); }
    catch (error) { errors.push(error.message); }
  });
});

async function until(predicate, label) {
  const end = Date.now() + 5000;
  while (!predicate()) {
    assert.deepEqual(errors, []);
    if (Date.now() >= end) assert.fail(label);
    await new Promise(resolve => setTimeout(resolve, 20));
  }
}

function assertMaterialPixels(png) {
  // Original flat south-face swatches, not vanilla textures.
  const expected = ore
    ? { iron: [124, 94, 81], deepIron: [92, 68, 64], diamond: [69, 131, 137], deepDiamond: [51, 94, 105] }
    : nether
      ? { netherrack: [118, 54, 54], soulSoil: [79, 56, 41], basalt: [54, 62, 73], smoothBasalt: [97, 101, 114] }
      : kind === 'masonry'
        ? { cobble: [90, 96, 105], mossy: [64, 83, 49], brick: [128, 109, 86], smooth: [143, 146, 152] }
        : kind === 'wood'
          ? { jungle: [120, 84, 56], cherry: [68, 41, 56], mangrove: [66, 53, 41], pale: [152, 148, 141] }
          : kind === 'glass'
            ? { clear: [124, 163, 178], blue: [34, 62, 142], red: [135, 23, 28], tinted: [81, 68, 105] }
            : kind === 'leaves'
              ? { spruce: [32, 81, 68], cherry: [165, 90, 126], oak: [60, 107, 36], pale: [116, 126, 105] }
              : plant
                ? { grass: [82, 120, 33], fern: [27, 93, 63], bush: [115, 76, 40], poppy: [129, 30, 25] }
                : water
                  ? { water: [39, 118, 191] }
                  : { sand: [165, 148, 95], gravel: [90, 84, 80], clay: [109, 120, 135], diorite: [135, 135, 129] };
  // Crossed faces receive two different directional light levels.
  const otherPlantFace = { grass: [108, 158, 44], fern: [35, 123, 83],
    bush: [152, 100, 52], poppy: [170, 39, 33] };
  const hits = Object.fromEntries(Object.keys(expected).map(name => [name, 0]));
  let placeholder = 0;
  for (let i = 0; i < png.data.length; i += 4) {
    for (const [name, rgb] of Object.entries(expected)) {
      const matches = variant => variant.every((v, c) => Math.abs(v - png.data[i + c]) <= 7);
      if (matches(rgb) || (plant && matches(otherPlantFace[name]))) hits[name]++;
    }
    const [r, g, b] = png.data.subarray(i, i + 3);
    if (r > b + 15 && r > 2 * g && b > 2 * g) placeholder++;
  }
  assert.equal(placeholder, 0, 'strict fixture must not use magenta placeholders');
  for (const [name, count] of Object.entries(hits)) {
    assert.ok(count > 100, `missing independent ${name} color: ${JSON.stringify(hits)}`);
  }
}

function changed(before, after) {
  assert.deepEqual([before.width, before.height], [after.width, after.height]);
  let count = 0;
  for (let i = 0; i < before.data.length; i += 4) {
    if ([0, 1, 2].some(c => Math.abs(before.data[i + c] - after.data[i + c]) >= 18)) count++;
  }
  return count;
}

await new Promise((resolve, reject) => {
  site.once('error', reject);
  site.listen(0, host, resolve);
});
let browser;
try {
  browser = await chromium.launch({ args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'] });
  const page = await browser.newPage({ viewport: { width: 780, height: 480 } });
  page.on('pageerror', error => errors.push(error.message));
  if (ore) await page.addInitScript(() => {
    const trackedWrites = new Set(['data-terrain-revision', 'data-terrain-mesh-builds',
      'data-entity-render-x', 'data-entities', 'data-entity-lead-x', 'data-vertices']);
    let counts = { stableWrites: 0, frameWrites: 0, bundleReads: 0 };
    const get = Element.prototype.getAttribute;
    const set = Element.prototype.setAttribute;
    Element.prototype.getAttribute = function (name) {
      if (this.id === 'game' && name === 'data-bundle-open') ++counts.bundleReads;
      return get.call(this, name);
    };
    Element.prototype.setAttribute = function (name, value) {
      if (this.id === 'game' && trackedWrites.has(name)) ++counts.stableWrites;
      if (this.id === 'game' && name === 'data-frame') ++counts.frameWrites;
      return set.call(this, name, value);
    };
    globalThis.resetDomCalls = () => { counts = { stableWrites: 0, frameWrites: 0, bundleReads: 0 }; };
    globalThis.readDomCalls = () => ({ ...counts });
  });
  const origin = `http://${host}:${site.address().port}`;
  await page.goto(origin);
  await page.evaluate(async ({ endpoint, username }) => {
    const bindings = await import('/pkg/radio_rust_web.js');
    await bindings.default();
    globalThis.naturalFixtureResult = bindings.probe_eagler_local_interactive(endpoint, username)
      .then(ok => ({ ok }), error => ({ error: String(error) }));
  }, { endpoint: origin.replace(/^http:/, 'ws:') + routePath, username: naturalTerrainUsername });
  const canvas = page.locator('#game');
  const screenshot = async () => PNG.sync.read(await canvas.screenshot());
  const stats = () => canvas.evaluate(({ dataset }) => ({
    serial: Number(dataset.terrainRemeshSerial),
    builds: Number(dataset.terrainColumnBuilds),
    cols: dataset.terrainRemeshedColumns,
  }));
  await until(() => peer?.chunkAcks === 1 && peer.keepAliveReplies === 1, 'strict natural column not acknowledged');
  await page.waitForFunction(() => document.querySelector('#game').dataset.terrainMeshCache === 'cached',
    null, { timeout: 4000 });
  assert.equal(await page.locator('#status').getAttribute('data-renderer'), 'webgl2');

  async function center() {
    const expectedAck = peer.teleportAcks + 1;
    const position = nonblocking ? [8.5, 1, 10.75] : withWitness ? [8.5, 1, 11.5] : naturalCamera.position;
    peer.sendTeleport({ ...naturalCamera, position, pitch: nonblocking ? 17.5 : naturalCamera.pitch });
    await until(() => peer.teleportAcks === expectedAck, 'camera teleport missing exact position echo');
    const z = position[2].toFixed(3);
    await page.waitForFunction(z => document.querySelector('#game').dataset.camera?.startsWith('8.500,2.620,' + z + ';'),
      z, { timeout: 4000 });
  }

  async function walk(predicate, label) {
    const count = peer.movement.length;
    await canvas.focus();
    await page.keyboard.down('w');
    try { await until(() => peer.movement.slice(count).some(predicate), label); }
    finally { await page.keyboard.up('w'); }
  }

  async function remesh(action) {
    const old = await stats();
    action();
    await page.waitForFunction(n => Number(document.querySelector('#game').dataset.terrainRemeshSerial) > n,
      old.serial, { timeout: 4000 });
    assert.deepEqual(await stats(), { serial: old.serial + 1, builds: old.builds + 1, cols: '0,0' });
  }

  await center();
  const before = await screenshot();
  assertMaterialPixels(before);
  if (withWitness) {
    const center = (Math.floor(before.height / 2) * before.width + Math.floor(before.width / 2)) * 4;
    const rgb = [...before.data.subarray(center, center + 3)];
    assert.ok([133, 69, 36].every((channel, i) => Math.abs(channel - rgb[i]) < 7),
      'center sees opaque red-sandstone through the cutout: ' + rgb);
    await canvas.click({ button: 'right' });
    await until(() => peer.hits.length === 1, 'exact full cutout cell target not observed');
  }
  if (water) {
    await canvas.click({ button: 'right' });
    await until(() => peer.hits.length === 1, 'ordinary targeting did not skip the visible water');
    await walk(pose => pose.onGround && !pose.collided && pose.z < 7.25, 'water was incorrectly treated as a solid wall');
    await center();
    await remesh(peer.lowerWater);
    assert.ok(changed(before, await screenshot()) > 100, 'authoritative water level did not change visible surface height');
    await canvas.click({ button: 'right' });
    await until(() => peer.hits.length === 2, 'lowered surface changed the ordinary solid target');
    assert.deepEqual(peer.hits, [5, 5]);
  } else if (plant) {
    await canvas.click({ button: 'right' });
    await until(() => peer.hits.length === 1, 'narrow plant target missing');
    await walk(pose => pose.onGround && !pose.collided && pose.z < 7.25, 'plant prevents walking in open space');
    await center();
    await remesh(peer.clearCenter);
    assert.ok(changed(before, await screenshot()) > 32, 'authoritative plant removal did not update pixels');
    await canvas.click({ button: 'right' });
    await until(() => peer.hits.length === 2, 'backing solid did not become the next target');
    assert.deepEqual(peer.hits, [7, 5]);
  } else {
    const obstructed = pose => pose.collided && pose.onGround && pose.z >= 8.29 && pose.z < 8.65;
    if (ore) await page.evaluate(() => resetDomCalls());
    await walk(obstructed, 'loaded solid wall did not collide');
    if (ore) {
      const calls = await page.evaluate(() => readDomCalls());
      assert.ok(calls.frameWrites >= 3, 'camera movement did not submit enough frames to measure DOM writes');
      assert.equal(calls.stableWrites, 0, 'camera-only draws must not rewrite unchanged scene diagnostics');
      assert.equal(calls.bundleReads, 0, 'live RAF must not read an unchanged DOM bundle attribute');
      console.log('Stable scene DOM operation count over camera-only frames:', calls);
    }
    await center();
    await remesh(peer.clearCenter);
    const hole = await screenshot();
    assert.ok(changed(before, hole) > (kind === 'glass' ? 22 : 100), 'authoritative single air block did not render a visible hole');
    if (withWitness) {
      await canvas.click({ button: 'right' });
      await until(() => peer.hits.length === 2, 'opaque witness did not become the next target');
      assert.deepEqual(peer.hits, [7, 6]);
    }
    await walk(obstructed, 'single-cell hole incorrectly permits whole-body passage');
    await center();
    await remesh(peer.clearPassage);
    assert.ok(changed(hole, await screenshot()) > 100, 'authoritative section update did not render the new passage');
    await walk(pose => pose.onGround && !pose.collided && pose.z < 7.4, 'player did not cross the opened solid lane');

  }

  socket.close(1000, 'natural terrain fixture complete');
  await until(() => peer.closed?.code === 1000, 'direct fixture did not close cleanly');
  assert.deepEqual(await page.evaluate(() => globalThis.naturalFixtureResult),
    { ok: 'Synthetic direct EaglerX interactive session completed' });
  assert.deepEqual(errors, []);
  console.log(water
    ? 'Chromium rendered pure-water tops and authority lowered a surface; walking and ordinary targeting ignored water as solid.'
    : plant
    ? 'Chromium drew four plant proxies, targeted the narrow bush and walked through before removal.'
    : ore
    ? 'Chromium/WASM verified strict iron and diamond ore pixels for stone and deepslate, collision, and passage after authoritative air updates.'
    : nether
      ? 'Chromium/WASM verified strict netherrack, soul soil, basalt and smooth basalt pixels, collision and authoritative passage.'
      : kind === 'glass'
        ? 'Chromium WebGL2 sees the opaque witness through the framed glass; the wire still selects and collides with glass until authoritative removal.'
        : kind === 'leaves'
          ? 'Chromium WebGL2 sees the opaque witness through four dry foliage proxies; aim and movement still hit the full-block bounds.'
          : kind === 'masonry' || kind === 'wood'
          ? `Chromium/WASM WebGL2 verified strict ${kind} proxy pixels, full wall collision, and passage after authoritative air updates.`
          : 'Chromium/WASM WebGL2 verified strict sand, gravel, clay and diorite pixels, clay collision, and one-column remeshing plus passage after authoritative air updates.');
} finally {
  await browser?.close();
  for (const ws of relay.clients) ws.terminate();
  await new Promise(resolve => relay.close(resolve));
  await new Promise(resolve => site.close(resolve));
}
