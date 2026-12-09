// Packaged Local Preview lifecycle; mocked WebGPU callbacks and actual WebGL2 fallback.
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
  console.error('Synthetic Local Preview synchronous WebGPU failure exceeded its bounded deadline.');
  process.exit(1);
}, 52_000);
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
      req.headers.authorization !== undefined || sessions.length >= 4 || sessions.some(s => !s.closed)) {
    faults++;
    socket.destroy();
    return;
  }
  relay.handleUpgrade(req, socket, head, ws => {
    const record = { ws, closed: false };
    sessions.push(record);
    const peer = createDirectInteractivePeer({
      column,
      validateMovement({ x, y, z, onGround }) {
        return x >= 8.49 && x < 9.8 && Math.abs(y - 1) < 0.003 && z >= 9.29 && z <= 12.51 && onGround;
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
        assert.ok(binary && bytes.length);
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
      } catch (error) {
        console.error('Local Preview peer rejected a frame:', error.message);
        faults++;
        ws.close(1002);
      }
    });
  });
});

async function until(predicate, ms, label = 'Expected bounded preview evidence not observed.') {
  const end = performance.now() + ms;
  do {
    assert.equal(faults, 0);
    if (await predicate()) return;
    await delay(25);
  } while (performance.now() < end);
  throw new Error(label);
}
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

  const mockModule = `
    export async function makeWebGpuRenderer(canvas, initialMesh, reportFailure) {
      const seen = globalThis.previewHookWitness;
      ++seen.bootstraps;
      seen.canvas = canvas;
      seen.deferredLoss = reportFailure;
      const empty = initialMesh();
      if (!(empty instanceof Float32Array) || empty.length !== 0) throw Error('unexpected startup mesh');
      let disposed = false;
      const fail = name => {
        if (disposed) throw Error('retired GPU callback');
        ++seen[name];
        if (seen.mode === name) {
          ++seen.throws;
          throw Error('synthetic immediate GPU '+name+' failure');
        }
      };
      return {
        replaceMesh(mesh) {
          if (!(mesh instanceof Float32Array) || mesh.length === 0 || mesh.length % 27)
            throw Error('missing live triangle payload');
          fail('replaceMesh');
        },
        draw(matrix) {
          if (!(matrix instanceof Float32Array) || matrix.length !== 20)
            throw Error('missing live camera transform');
          fail('draw');
        },
        dispose() { if (!disposed) ++seen.disposals; disposed = true; },
      };
    }`;
  const assets = new Set([url, ...['/local-preview.js', '/local-preview.css', '/webgpu.js',
    '/pkg/radio_rust_web.js', '/pkg/radio_rust_web_bg.wasm', '/favicon.ico'].map(path => origin + path)]);
  const sockets = [];
  const read = () => {
    const w = globalThis.previewHookWitness;
    return { bootstraps:w.bootstraps, replaceMesh:w.replaceMesh, draw:w.draw,
      throws:w.throws, disposals:w.disposals };
  };
  for (const mode of ['replaceMesh', 'draw']) {
    const prior = sessions.length;
    const context = await browser.newContext({ serviceWorkers:'block', viewport:{width:920,height:720} });
    try {
      await context.addInitScript(mode => {
        Object.defineProperty(Navigator.prototype,'gpu',{configurable:true,get:()=>({})});
        globalThis.previewHookWitness={mode,bootstraps:0,replaceMesh:0,draw:0,throws:0,disposals:0};
        const ready = new Set();
        globalThis.previewObservedLocalStates = ready;
        new MutationObserver(() => {
          const state = document.getElementById('local-preview-status')?.dataset.state;
          if (state) ready.add(state);
        }).observe(document,{childList:true,subtree:true,attributes:true,attributeFilter:['data-state']});
      }, mode);
      const requests = [];
      await context.route('**/*', route => {
        const request=route.request();
        if(request.method()!=='GET'||!assets.has(request.url())) { faults++; return route.abort(); }
        const path=new URL(request.url()).pathname;
        requests.push(path);
        if(path==='/webgpu.js') return route.fulfill({status:200,contentType:'text/javascript',body:mockModule});
        return route.continue();
      });
      const page = await context.newPage();
      page.on('pageerror', error => { faults++; console.error(error); });
      page.on('websocket', socket => {
        if (socket.url() !== origin.replace(/^http:/,'ws:') + '/local-direct-preview') faults++;
        sockets.push(socket.url());
      });
      await page.goto(url);
      const state=page.locator('#local-preview-status');
      const join=page.locator('#local-preview-join'), leave=page.locator('#local-preview-leave');
      const renderer=page.locator('#status'), canvas=page.locator('#game');
      const inventory=page.locator('#local-preview-inventory');
      await until(async () => await state.getAttribute('data-state')==='idle' && await join.isEnabled(), 4000);
      await join.dispatchEvent('click');
      await join.evaluate(node=>node.click());
      assert.equal(sockets.length,prior);
      assert.ok(!requests.some(p=>p==='/webgpu.js'||p.startsWith('/pkg/')));
      await join.click();
      await until(async () => sessions[prior]?.closed &&
        await state.getAttribute('data-state')==='error' && (await page.evaluate(read)).disposals===1,
        8500,'First GPU hook failure did not retire its only socket.');
      assert.match(await state.textContent(), /WebGPU stopped\. The next Join will use WebGL2\./);
      const failed=await page.evaluate(read);
      assert.deepEqual(failed,{bootstraps:1,replaceMesh:1,draw:mode==='draw'?1:0,throws:1,disposals:1});
      assert.equal(await page.evaluate(() => previewObservedLocalStates.has('active')),false,
        'failing first GPU frame must not publish active');
      assert.equal(await inventory.isVisible(), false);
      assert.equal(sockets.length,prior+1);
      assert.equal(sessions.length,prior+1);
      assert.equal(await join.isDisabled(),true);
      await until(()=>join.isEnabled(),6500,'No retry after renderer failure cooldown.');
      assert.equal(sockets.length,prior+1,'GPU exception must not auto-dial fallback');
      assert.equal(sessions.length,prior+1);
      await join.dispatchEvent('click');
      await join.evaluate(node=>node.click());
      assert.equal(sockets.length,prior+1,'synthetic retry must not dial');
      await join.click();
      await until(async () => await state.getAttribute('data-state')==='active' &&
        await renderer.getAttribute('data-renderer')==='webgl2' &&
        Number(await canvas.getAttribute('data-vertices'))>0,9000,'Trusted retry did not render with WebGL2.');
      assert.equal(await canvas.evaluate(node=>node===previewHookWitness.canvas),false,
        'fresh WebGL2 retry must not reuse GPU canvas');
      assert.deepEqual(await page.evaluate(read),failed,'retry called failed GPU hooks again');
      assert.equal(requests.filter(p=>p==='/webgpu.js').length,1);
      assert.equal(sockets.length,prior+2);
      assert.equal(sessions.length,prior+2);
      await until(()=>sessions[prior+1].peer.chunkAcks===1 && sessions[prior+1].peer.keepAliveReplies===1,2400);
      await page.evaluate(()=>previewHookWitness.deferredLoss('stale'));
      sessions[prior+1].peer.keepAlive();
      await until(()=>sessions[prior+1].peer.keepAliveReplies===2,2400,'Stale failure disturbed the fresh owner.');
      await leave.click();
      await until(async()=>sessions[prior+1].closed && await state.getAttribute('data-state')==='closed',7000);
      assert.equal(sockets.length,prior+2);
      assert.equal(sessions.length,prior+2);
      assert.equal(faults,0);
    } finally { await context.close(); }
  }
  console.log('Packaged Local Preview: synchronous MOCK WebGPU upload/draw failures each retire one socket before first active frame; only trusted Join retries on fresh actual WebGL2.');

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
