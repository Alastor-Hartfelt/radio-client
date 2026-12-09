// Actual packaged Rust/Wasm + Chromium, independent synthetic protocol peer.
// This test never contacts or requires the separately owned native proxy.
import assert from 'node:assert/strict';
import { once } from 'node:events';
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { setTimeout as delay } from 'node:timers/promises';
import { WebSocketServer } from 'ws';
import { chromium } from 'playwright';
import { createDirectInteractivePeer } from './direct-interactive-peer.mjs';

const host = '127.0.0.1', path = '/local-creative-roundtrip.html', route = '/local-direct-creative-roundtrip';
const quiet = Buffer.from('RadioFixture'), ordinary = Buffer.from('Radio');
const target = Buffer.from('0000020000008001', 'hex');
const support = Buffer.from('0000020000008000', 'hex');
const update = raw => Buffer.concat([Buffer.from([8]), target, Buffer.from([raw])]);
const properties = Buffer.from([0x12, 0, 1, 46, ...Array(36).fill(0), 1,1,0,0, ...Array(10).fill(0)]);
assert.ok(process.argv.length === 2 || (process.argv.length === 3 && process.argv[2] === '--abnormal'));
const abnormal = process.argv.includes('--abnormal');
const watchdog = setTimeout(() => {
  console.error('Scoped Creative roundtrip exceeded its bounded Chromium deadline.');
  process.exit(1);
}, 42_000);
function column() {
  const blocks = Buffer.alloc(2048);
  for (let z = 0; z < 16; ++z) blocks.writeBigUInt64BE(0x1111111111111111n, z * 8);
  blocks.writeBigUInt64BE(0x221222n << 20n, (16 + 8) * 8);
  blocks.writeBigUInt64BE(0x110111n << 20n, (32 + 8) * 8);
  const count = Buffer.alloc(4); count.writeUInt16BE(267);
  const section = Buffer.concat([count, Buffer.from([4, 3, 0, 1, 9]), blocks, Buffer.alloc(2)]);
  return Buffer.concat([Buffer.from([0x2d]), Buffer.alloc(9),
    Buffer.from([0x80 | (section.length & 127), section.length >> 7]), section, Buffer.alloc(7)]);
}
const mime = new Map([
 ['/pkg/radio_rust_web.js','text/javascript'],
 ['/pkg/radio_rust_web_bg.wasm','application/wasm'],
]);
const failures = [], writes = [];
let browser, socket, peer, origin, connections = 0;
let intent = 'none';
const server = createServer(async (req,res) => {
  if (req.socket.remoteAddress !== host || req.method !== 'GET' || req.headers.host !== new URL(origin).host)
    return res.writeHead(403).end();
  if (req.url === path || req.url === '/local-preview.html') {
    const socket = origin.replace(/^http:/, 'ws:') + route;
    const csp = `default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'unsafe-inline'; connect-src ${origin}/pkg/radio_rust_web_bg.wasm ${socket}; base-uri 'none'; form-action 'none'; frame-ancestors 'none'`;
    return res.writeHead(200, {'content-type':'text/html', 'content-security-policy':csp}).end(
      '<!doctype html><p id="status"></p><canvas id="game" tabindex="0" style="width:640px;height:400px"></canvas>');
  }
  if (!mime.has(req.url)) return res.writeHead(404).end();
  try {
    const body = await readFile(new URL('../site' + req.url, import.meta.url));
    res.writeHead(200, {'content-type':mime.get(req.url)}).end(body);
  } catch { res.writeHead(500).end(); }
});
const relay = new WebSocketServer({ noServer:true, maxPayload:4096, perMessageDeflate:false });
server.on('upgrade',(req, connection, head) => {
  if (req.url !== route || req.headers.origin !== origin || req.socket.remoteAddress !== host ||
      req.headers.cookie !== undefined || req.headers.authorization !== undefined || ++connections !== 1) {
    failures.push('unexpected socket');
    connection.destroy();
    return;
  }
  relay.handleUpgrade(req, connection, head, wire => {
    socket = wire;
    const accept = bytes => socket.send(bytes);
    peer = createDirectInteractivePeer({
      column,
      validateMovement({x,y,z,yaw,pitch,onGround}) {
        return near(x,8.5,.01) && near(y,1,.01) && near(Math.abs(yaw),180,.01) && near(pitch,22,.01)
          && z >= 6.8 && z <= 12.51 && onGround;
      },
      send(bytes) {
        if (peer.trace.length === 2 && bytes[0] === 5) {
          bytes = Buffer.concat([Buffer.from([5, quiet.length]), quiet, bytes.subarray(7)]);
        } else if (bytes[0] === 0x48) {
          bytes = Buffer.from(bytes);
          bytes.writeDoubleBE(8.5,3);
          bytes.writeDoubleBE(12.5,19);
          bytes.writeFloatBE(22,55);
        }
        accept(bytes);
      },
      onPlayMessage(bytes) {
        if (bytes[0] === 0x2c && bytes.length === 1) return true; // Stock loaded signal.
        if (bytes[0] === 0x29 && intent === 'dig' && writes.length === 0) {
          assert.deepEqual(bytes, Buffer.concat([Buffer.from([0x29,0]),target,Buffer.from([3,1])]));
          writes.push('dig1'); return true;
        }
        if (bytes[0] === 0x42 && intent === 'place' && writes.length === 2) {
          assert.equal(bytes.length,26);
          assert.deepEqual(bytes.subarray(0,11),Buffer.concat([Buffer.from([0x42,0]),support,Buffer.from([1])]));
          const f = [11,15,19].map(i => bytes.readFloatBE(i));
          assert.ok(near(f[0],.5,.03)&&near(f[1],1,.0001)&&near(f[2],.5,.09),JSON.stringify(f));
          assert.deepEqual([...bytes.subarray(23)],[0,0,2]);
          writes.push('place2'); return true;
        }
        if (bytes.equals(Buffer.from([0x3f,0])) && (writes.length === 1 || writes.length === 3)) {
          writes.push('swing'); return true;
        }
        return false;
      }
    });
    wire.on('message',(wireBytes,binary) => {
      try {
        let bytes = wireBytes;
        const n = peer.trace.length;
        if (n === 0) {
          assert.deepEqual(bytes.subarray(-quiet.length-2), Buffer.concat([Buffer.from([0,quiet.length]),quiet]));
          bytes = Buffer.concat([bytes.subarray(0,-quiet.length-1),Buffer.from([ordinary.length]),ordinary]);
        } else if (n === 1) {
          assert.deepEqual(bytes,Buffer.concat([Buffer.from([4,quiet.length]),quiet,Buffer.alloc(6)]));
          bytes = Buffer.concat([Buffer.from([4,ordinary.length]),ordinary,Buffer.alloc(6)]);
        } else if (n === 8 && bytes[0] === 0x1f) {
          assert.deepEqual([1,9,17].map(i=>bytes.readDoubleBE(i)),[8.5,1,12.5]);
          assert.equal(bytes.readFloatBE(29),22);
          bytes = Buffer.from(bytes);
          bytes.writeDoubleBE(8,1);bytes.writeDoubleBE(12,17);bytes.writeFloatBE(0,29);
        }
        peer.receive(bytes,binary);
      } catch(e) { failures.push(e.message); wire.close(1002); }
    });
  });
});
function near(a,b,t) { return Number.isFinite(a) && Math.abs(a-b)<=t; }
async function until(fn, label, ms=6500) {
  const end = performance.now()+ms;
  do {
    if(failures.length) throw Error(label+': '+failures.join(';'));
    if(await fn())return;
    await delay(20);
  }while(performance.now()<end);
  throw Error(label);
}
try {
  server.listen(0,host); await once(server,'listening');
  origin = 'http://'+host+':'+server.address().port;
  browser = await chromium.launch({ timeout: 6500, args:[
    `--proxy-server=${origin}`, '--proxy-bypass-list=<-loopback>;127.0.0.1',
    '--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1',
    '--disable-background-networking', '--disable-component-update', '--disable-quic', '--disable-sync',
    '--use-angle=swiftshader','--enable-unsafe-swiftshader','--ignore-gpu-blocklist',
  ]});
  const context = await browser.newContext({viewport:{width:800,height:700},serviceWorkers:'block'});
  const page = await context.newPage();
  const allowed = new Set([path, '/local-preview.html', '/favicon.ico', ...mime.keys()]
    .map(value => origin + value));
  await context.route('**/*', request => {
    const req = request.request();
    if (req.method() === 'GET' && allowed.has(req.url())) return request.continue();
    failures.push('out-of-scope request');
    return request.abort();
  });
  page.on('pageerror', error=>failures.push(error.message));
  await page.goto(origin+'/local-preview.html');
  async function bind() {
    return page.evaluate(async () => {
      const module = await import('/pkg/radio_rust_web.js');
      await module.default();
      try {
        const handle = module.probe_eagler_local_creative_roundtrip();
        handle.done.then(value => { globalThis.roundtripDone = {ok:true,value}; },
          error => {globalThis.roundtripDone = {ok:false,value:String(error)};});
        return 'spawned';
      } catch(e) { return String(e); }
    });
  }
  assert.match(await bind(),/exact numeric loopback/);assert.equal(connections,0);
  await page.goto(origin+path);
  assert.equal(await bind(),'spawned');
  assert.match(await bind(),/one join per document/);
  const canvas = page.locator('#game');
  await canvas.focus();
  const stage = async expected => until(async () => await canvas.getAttribute('data-creative-roundtrip-stage') === expected,
    'missing stage '+expected);
  const keyStage = async (key,expected) => {
    await page.keyboard.down(key);
    try { await stage(expected); } finally { await page.keyboard.up(key); }
  };
  try {
    await stage('closed-wall');
    assert.equal(await page.locator('#status').getAttribute('data-renderer'),'webgl2');
    assert.ok(Number(await canvas.getAttribute('data-vertices'))>0);
    peer.sendPlay(properties);peer.sendPlay(Buffer.from([0x69,0]));
    await keyStage('w','retreat');
    await keyStage('s','break-aim');
    await canvas.dispatchEvent('click');
    await canvas.dispatchEvent('pointerdown', { pointerType:'mouse', isPrimary:true, pointerId:1, button:0, buttons:1 });
    await canvas.dispatchEvent('pointerup', { pointerType:'mouse', isPrimary:true, pointerId:1, button:0, buttons:0 });
    await canvas.click({button:'right'});
    const box=await canvas.boundingBox();
    await page.mouse.move(box.x+box.width/2,box.y+box.height/2);
    await page.mouse.down({button:'left'});
    await page.mouse.down({button:'right'});
    await page.mouse.up({button:'right'});
    await page.mouse.up({button:'left'});
    await delay(85);
    assert.deepEqual(writes,[], 'wrong button, scripted gesture and mouse chord are inert');
    intent = 'dig';
    await canvas.click({button:'left'});
    await until(()=>writes.length===2,'dig+main swing missing');
    await stage('breaking');
    peer.sendPlay(update(0));
    await delay(90);
    assert.equal(await canvas.getAttribute('data-creative-roundtrip-stage'),'breaking');
    peer.sendPlay(Buffer.from([4,1]));
    await stage('north');
    await keyStage('w','south');
    await keyStage('s','place-aim');
    intent = 'place';
    await canvas.click({button:'right'});
    await until(()=>writes.length===4,'place+main swing missing');
    await stage('placing');
    peer.sendPlay(Buffer.from([4,2]));
    await delay(90);
    assert.equal(await canvas.getAttribute('data-creative-roundtrip-stage'),'placing');
    peer.sendPlay(update(1));
    await stage('reblocked-wall');
    await keyStage('w','gameplay-verified');
    assert.ok(peer.movement.some(m=>m.collided&&m.onGround&&near(m.z,9.3,.02)));
    const heartbeats=peer.keepAliveReplies;
    peer.keepAlive();
    await until(()=>peer.keepAliveReplies===heartbeats+1,'post-proof heartbeat');
    assert.equal(await page.evaluate(()=>globalThis.roundtripDone),undefined);
    assert.deepEqual(writes,['dig1','swing','place2','swing']);
    assert.equal(connections,1);
    if (abnormal) socket.terminate(); else socket.close(1000);
    await until(async()=>Boolean(await page.evaluate(()=>globalThis.roundtripDone)),'distinct socket settlement missing');
    const outcome=await page.evaluate(()=>globalThis.roundtripDone);
    assert.equal(outcome.ok,!abnormal,JSON.stringify(outcome));
    console.log('actual Chromium WebGL2 scoped synthetic round trip verified, socket closure '+(abnormal?'rejected':'normal'));
  } catch(error) {
    console.error('roundtrip snapshot', await canvas.evaluate(node=>({stage:node.dataset.creativeRoundtripStage,camera:node.dataset.camera,ground:node.dataset.grounded, active:node.dataset.fixtureRenderActive})), {writes, motion:peer?.movement.slice(-3), failures, done:await page.evaluate(()=>globalThis.roundtripDone)});
    throw error;
  }
} finally {
  await browser?.close();
  for(const wire of relay.clients)wire.terminate();
  await new Promise(ok=>relay.close(ok));
  await new Promise(ok=>server.close(ok));
  clearTimeout(watchdog);
}
