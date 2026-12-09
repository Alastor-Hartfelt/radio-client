import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import http from 'node:http';
import { chromium } from 'playwright';
import { PNG } from 'pngjs';
import { WebSocketServer } from 'ws';
import {
  adjacentTerrain, adjacentTerrainPath, adjacentTerrainUsername, createAdjacentTerrainPeer,
} from './adjacent-terrain-peer.mjs';

const jsPath = '/pkg/radio_rust_web.js';
const wasmPath = '/pkg/radio_rust_web_bg.wasm';
const server = http.createServer(async ({ url }, res) => {
  if (url === '/') return res.writeHead(200, { 'Content-Type': 'text/html' })
    .end('<!doctype html><p id="status"></p><canvas id="game" tabindex="0" style="width:720px;height:400px"></canvas>');
  if (url !== jsPath && url !== wasmPath) return res.writeHead(404).end();
  try {
    const bytes = await readFile(new URL('../site' + url, import.meta.url));
    res.writeHead(200, { 'Content-Type': url === jsPath ? 'text/javascript' : 'application/wasm' }).end(bytes);
  } catch {
    res.writeHead(500).end();
  }
});

const relay = new WebSocketServer({ noServer: true, maxPayload: 4096 });
const errors = [];
let peer;
let socket;
server.on('upgrade', (req, connection, head) => {
  if (req.url !== adjacentTerrainPath || req.headers.origin !== `http://127.0.0.1:${server.address().port}`) {
    connection.destroy();
    return;
  }
  relay.handleUpgrade(req, connection, head, ws => relay.emit('connection', ws));
});
relay.on('connection', ws => {
  socket = ws;
  peer = createAdjacentTerrainPeer({ send: bytes => ws.send(bytes) });
  ws.on('error', error => errors.push(error));
  ws.on('message', (data, binary) => {
    try {
      peer.receive(data, binary);
    } catch (error) {
      errors.push(error);
      ws.close(1002, 'invalid adjacent terrain fixture packet');
    }
  });
  ws.on('close', (code, reason) => {
    try {
      peer.observeClose(code, reason);
    } catch (error) {
      errors.push(error);
    }
  });
});

async function eventually(predicate, label) {
  const until = Date.now() + 5000;
  while (!predicate()) {
    assert.deepEqual(errors, []);
    if (Date.now() > until) assert.fail(label);
    await new Promise(resolve => setTimeout(resolve, 20));
  }
}

function changedPixels(before, after, threshold = 12) {
  assert.deepEqual([before.width, before.height], [after.width, after.height]);
  let count = 0;
  for (let i = 0; i < before.data.length; i += 4) {
    if ([0, 1, 2].some(j => Math.abs(before.data[i + j] - after.data[i + j]) >= threshold)) count++;
  }
  return count;
}

await new Promise((resolve, reject) => {
  server.once('error', reject);
  server.listen(0, '127.0.0.1', resolve);
});
let browser;
try {
  browser = await chromium.launch({ args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'] });
  const page = await browser.newPage({ viewport: { width: 780, height: 480 } });
  page.on('pageerror', error => errors.push(error));
  const origin = `http://127.0.0.1:${server.address().port}`;
  await page.goto(origin);
  await page.evaluate(async ({ url, username }) => {
    const bindings = await import('/pkg/radio_rust_web.js');
    await bindings.default();
    globalThis.adjacentFixtureResult = bindings.probe_eagler_local_interactive(url, username)
      .then(ok => ({ ok }), error => ({ error: String(error) }));
  }, { url: origin.replace(/^http:/, 'ws:') + adjacentTerrainPath, username: adjacentTerrainUsername });

  const canvas = page.locator('#game');
  const snapshot = async () => PNG.sync.read(await canvas.screenshot());
  const stats = () => canvas.evaluate(({ dataset }) => ({
    residentPath: dataset.terrainMeshCache,
    serial: Number(dataset.terrainRemeshSerial),
    builds: Number(dataset.terrainColumnBuilds),
    columns: (dataset.terrainRemeshedColumns ?? '').split(';').filter(Boolean),
  }));

  await eventually(() => peer?.chunkAcks === 1 && peer.keepAliveReplies === 1, 'initial terrain or heartbeat missing');
  await page.waitForFunction(() => document.querySelector('#game').dataset.terrainMeshCache === 'cached',
    null, { timeout: 5000 });
  assert.equal(await page.locator('#status').getAttribute('data-renderer'), 'webgl2');
  let previous = await stats();
  assert.ok(Number.isInteger(previous.serial) && Number.isInteger(previous.builds), 'missing terrain remesh counters');

  async function terrainStep(send, columns, label) {
    const baseline = previous.serial;
    send();
    await page.waitForFunction(n => Number(document.querySelector('#game').dataset.terrainRemeshSerial) > n,
      baseline, { timeout: 5000 });
    const next = await stats();
    assert.equal(next.residentPath, 'cached', label + ': must not fall back to full-world remesh');
    assert.equal(next.serial, baseline + 1, label + ': one terrain refresh');
    assert.equal(next.builds, previous.builds + columns.length, label + ': exact primitive rebuild count');
    assert.deepEqual([...next.columns].sort(), [...columns].sort(), label + ': exact rebuilt columns');
    previous = next;
  }

  await terrainStep(peer.loadWest, ['-1,0', '0,0'], 'load west');
  await terrainStep(peer.loadEast, ['0,0', '1,0'], 'load east');
  peer.sendTeleport(adjacentTerrain.camera);
  await eventually(() => peer.teleportAcks === 1, 'view teleport was not acknowledged');
  await page.waitForFunction(() => document.querySelector('#game').dataset.camera?.includes('14.50'),
    null, { timeout: 4000 });

  const loaded = await snapshot();
  await terrainStep(peer.clearInterior, ['0,0'], 'interior block update');
  const interior = await snapshot();
  assert.ok(changedPixels(loaded, interior) > 30, 'interior update should expose a visible hole');
  await terrainStep(peer.clearBorder, ['0,0', '1,0'], 'shared border block update');
  const border = await snapshot();
  assert.ok(changedPixels(interior, border) > 30, 'seam update should change the rendered wall');

  const entityBaseline = await stats();
  async function entityX(action, x) {
    action();
    await page.waitForFunction(value => {
      const rendered = document.querySelector('#game').dataset.entityRenderX;
      return rendered && Math.abs(Number(rendered) - value) < 0.00001;
    }, x, { timeout: 4000 });
    assert.deepEqual(await stats(), entityBaseline, 'entity-only update must preserve terrain cache counters');
  }
  await entityX(peer.spawnPig, adjacentTerrain.pigX);
  await entityX(peer.movePig, adjacentTerrain.movedPigX);
  peer.removePig();
  await page.waitForFunction(() => document.querySelector('#game').dataset.entities === '0',
    null, { timeout: 4000 });
  assert.deepEqual(await stats(), entityBaseline, 'entity removal must preserve terrain cache counters');

  await terrainStep(peer.forgetEast, ['0,0'], 'unload east');
  const unloaded = await snapshot();
  assert.ok(changedPixels(border, unloaded) > 200, 'unload must remove visible east geometry');
  await terrainStep(peer.reloadEast, ['0,0', '1,0'], 'reload east');
  const reloaded = await snapshot();
  assert.ok(changedPixels(unloaded, reloaded) > 200, 'reload must restore visible east geometry');
  assert.ok(changedPixels(border, reloaded) < 12, 'reload must preserve the resident column edits and restore the same view');

  // The interactive fixture requires a real movement report before clean closure.
  await canvas.focus();
  await page.keyboard.down('w');
  try { await eventually(() => peer.movement.length > 0, 'client did not send Play movement'); }
  finally { await page.keyboard.up('w'); }
  socket.close(1000, 'adjacent terrain fixture complete');
  await eventually(() => peer.closed?.code === 1000, 'client did not close cleanly');
  assert.deepEqual(await page.evaluate(() => globalThis.adjacentFixtureResult),
    { ok: 'Synthetic direct EaglerX interactive session completed' });
  assert.deepEqual(errors, []);
  console.log('Chromium/WASM WebGL2 verified three resident columns, visible interior/border edits, exact local remeshing, unload/reload, and no entity-only terrain rebuild.');
} finally {
  await browser?.close();
  for (const ws of relay.clients) ws.terminate();
  await new Promise(resolve => relay.close(resolve));
  await new Promise(resolve => server.close(resolve));
}
