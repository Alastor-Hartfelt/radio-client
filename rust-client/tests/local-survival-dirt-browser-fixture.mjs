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

const host = '127.0.0.1', path = '/local-survival-dirt.html', route = '/local-direct-survival-dirt';
const quiet = Buffer.from('RadioFixture'), ordinary = Buffer.from('Radio');
const target = Buffer.from('0000020000008001', 'hex');
const update = raw => Buffer.concat([Buffer.from([8]), target, Buffer.from([raw])]);
const emptyMenu = Buffer.from([0x12, 0, 1, 46, ...Array(47).fill(0)]);
const occupiedMenu = Buffer.from([0x12, 0, 0, 46, 1, 1, 0, 0, ...Array(46).fill(0)]);
const mode = process.argv[2];
assert.ok(process.argv.length === 2 || ['--abort', '--abnormal', '--setup-expiry', '--lease-expiry', '--unexpected-write', '--unsolicited-clean'].includes(mode));
const aborted = mode === '--abort';
const abnormal = mode === '--abnormal';
const setupExpiry = mode === '--setup-expiry';
const watchdog = setTimeout(() => {
  console.error('Scoped Survival dirt exceeded its bounded Chromium deadline.');
  process.exit(1);
}, 42_000);
function column() {
  const blocks = Buffer.alloc(2048);
  for (let z = 0; z < 16; ++z) blocks.writeBigUInt64BE(0x1111111111111111n, z * 8);
  blocks.writeBigUInt64BE(0x222222n << 20n, (16 + 8) * 8);
  blocks.writeBigUInt64BE(0x220222n << 20n, (32 + 8) * 8);
  const count = Buffer.alloc(4); count.writeUInt16BE(267);
  const section = Buffer.concat([count, Buffer.from([4, 3, 0, 1, 10]), blocks, Buffer.alloc(2)]);
  return Buffer.concat([Buffer.from([0x2d]), Buffer.alloc(9),
    Buffer.from([0x80 | (section.length & 127), section.length >> 7]), section, Buffer.alloc(7)]);
}
const mime = new Map([
 ['/pkg/radio_rust_web.js','text/javascript'],
 ['/local-survival-dirt.js','text/javascript'],
 ['/local-creative-roundtrip.css','text/css'],
 ['/pkg/radio_rust_web_bg.wasm','application/wasm'],
]);
const failures = [], writes = [];
let browser, socket, peer, origin, connections = 0;
let closeCode;
let intent = 'none', startAckAt, ready = 0, allowReady = false, allowWalk = false;
const server = createServer(async (req,res) => {
  if (req.socket.remoteAddress !== host || req.method !== 'GET' || req.headers.host !== new URL(origin).host)
    return res.writeHead(403).end();
  if (req.url === path || req.url === '/local-preview.html') {
    const socket = origin.replace(/^http:/, 'ws:') + route;
    const csp = `default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; connect-src ${origin}/pkg/radio_rust_web_bg.wasm ${socket}; base-uri 'none'; form-action 'none'; frame-ancestors 'none'`;
    return res.writeHead(200, {'content-type':'text/html', 'content-security-policy':csp}).end(
      req.url === path ? await readFile(new URL('../site' + req.url, import.meta.url))
        : '<!doctype html><p id="status"></p>');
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
    wire.on('close', code => { closeCode = code; });
    const accept = bytes => socket.send(bytes);
    peer = createDirectInteractivePeer({
      column,
      validateMovement({x,y,z,yaw,pitch,onGround}) {
        return near(x,8.5,.01) && near(y,1,.01) && near(Math.abs(yaw),180,.01) && near(pitch,22,.01)
          && z >= 7.45 && z < 11.5 && onGround && allowWalk;
      },
      send(bytes) {
        if (peer.trace.length === 2 && bytes[0] === 5) {
          bytes = Buffer.concat([Buffer.from([5, quiet.length]), quiet, bytes.subarray(7)]);
        } else if (bytes[0] === 0x31) {
          bytes = Buffer.from(bytes);
          assert.equal(bytes[bytes.length - 9], 1);
          bytes[bytes.length - 9] = 0; // Survival
        } else if (bytes[0] === 0x48) {
          bytes = Buffer.from(bytes);
          bytes.writeDoubleBE(8.5,3);
          bytes.writeDoubleBE(11.5,19);
          bytes.writeFloatBE(22,55);
        }
        accept(bytes);
      },
      onPlayMessage(bytes) {
        if (bytes[0] === 0x2c) {
          assert.deepEqual(bytes, Buffer.from([0x2c]));
          assert.ok(allowReady && ready === 0, 'premature or duplicate Player Loaded');
          ready++;
          return true;
        }
        assert.equal(intent, 'dig', 'unexpected gameplay write');
        const index = writes.length;
        const expected = [
          Buffer.concat([Buffer.from([0x29,0]),target,Buffer.from([3,1])]),
          Buffer.from([0x3f,0]),
          Buffer.concat([Buffer.from([0x29,2]),target,Buffer.from([3,2])]),
        ][index];
        assert.deepEqual(bytes, expected, 'only START1, main hand swing, FINISH2');
        if (index === 2) {
          assert.ok(!aborted && Number.isFinite(startAckAt) && performance.now() - startAckAt >= 725,
            'FINISH must await the ACK and the complete grounded hold');
        }
        writes.push(['start1','swing','finish2'][index]);
        return true;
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
          assert.deepEqual([1,9,17].map(i=>bytes.readDoubleBE(i)),[8.5,1,11.5]);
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
  await context.addInitScript(() => {
    // Capture the production deadlines and advance only the sampled monotonic
    // clock in this portable run. RAF, actual controls and wire stay real.
    const native = globalThis.setTimeout.bind(globalThis);
    const now = performance.now.bind(performance);
    let offset = 0;
    const captured = new Map();
    Object.defineProperty(performance, 'now', { value: () => now() + offset });
    globalThis.setTimeout = (fn, delay, ...args) => {
      if (delay === 15_000 || delay === 315_000) captured.set(delay, () => fn(...args));
      return native(fn, delay, ...args);
    };
    globalThis.leaseTimers = {
      captured: () => [...captured.keys()],
      advance(delta) { offset += delta; },
      invoke(delay) { captured.get(delay)(); },
    };
  });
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
  const offPage = await page.evaluate(async () => {
    const module = await import('/pkg/radio_rust_web.js');
    await module.default();
    try { module.probe_eagler_local_survival_dirt(); return 'unexpected join'; }
    catch (error) { return String(error); }
  });
  assert.match(offPage, /exact numeric loopback/);
  assert.equal(connections,0);
  await page.goto(origin+path);
  const join = page.locator('#local-join');
  const canvas = page.locator('#game');
  const status = page.locator('#local-session-status');
  const leave = page.locator('#local-leave');
  await join.dispatchEvent('click');
  assert.equal(connections,0,'automated synthetic click cannot arm the UI');
  await join.click();
  const stage = expected => until(async () => await canvas.getAttribute('data-survival-dirt-stage') === expected,
    'missing stage '+expected);
  try {
    await stage('waiting');
    await until(() => peer?.chunkAcks === 1 && peer.keepAliveReplies === 1, 'native-like initial keep/batch');
    assert.equal(await page.locator('#status').getAttribute('data-renderer'),'webgl2');
    assert.ok(Number(await canvas.getAttribute('data-vertices'))>0);
    allowReady = true;
    peer.sendPlay(Buffer.from([0x26,13,0,0,0,0]));
    await until(() => ready === 1, 'exact ready receipt');
    peer.sendPlay(occupiedMenu);
    peer.sendPlay(Buffer.from([0x69,0]));
    await delay(75);
    assert.equal(await canvas.getAttribute('data-survival-dirt-stage'),'waiting','nonselected occupied slot must not arm sparse hand');
    peer.sendPlay(emptyMenu);
    await stage('ready');
    assert.equal(await leave.isDisabled(), true, 'operator Leave must not arm before gameplay proof');
    assert.deepEqual(await page.evaluate(()=>leaseTimers.captured()), [15_000]);
    if (setupExpiry) {
      await page.evaluate(()=>{ leaseTimers.advance(15_001); leaseTimers.invoke(15_000); });
      await stage('retired');
      await status.locator('xpath=self::*[@data-state="error"]').waitFor({timeout:4000});
      assert.deepEqual(writes, []);
      assert.equal(connections, 1);
      console.log('Uncompleted Dirt operator retains exact 15s setup/action deadline.');
    } else {
    await canvas.focus();
    await canvas.dispatchEvent('pointerdown', { pointerType:'mouse', isPrimary:true, pointerId:1, button:0, buttons:1 });
    await canvas.dispatchEvent('pointerup', { pointerType:'mouse', isPrimary:true, pointerId:1, button:0, buttons:0 });
    await canvas.click({ button:'right' });
    const box=await canvas.boundingBox();
    await page.mouse.move(box.x+box.width/2,box.y+box.height/2);
    const init = peer.movement.length;
    await page.keyboard.down('w');
    await delay(100);
    assert.deepEqual(writes,[]);
    assert.equal(peer.movement.length, init, 'early held W emits no movement');
    intent = 'dig';
    await page.mouse.down({button:'left'});
    await until(()=>writes.length===2,'single START and main swing');
    await stage('holding');
    if (aborted) {
      await page.mouse.up({button:'left'});
      await stage('retired');
      await status.locator('xpath=self::*[@data-state="error"]').waitFor({timeout:4000});
      assert.deepEqual(writes,['start1','swing']);
      assert.equal(connections,1);
      console.log('Scoped Dirt early trusted release retires without ABORT/FINISH/retry.');
    } else {
      await delay(880);
      assert.deepEqual(writes,['start1','swing'], 'timer cannot advance before same-socket ACK1');
      startAckAt = performance.now();
      peer.sendPlay(Buffer.from([4,1]));
      await until(()=>writes.length===3,'FINISH after ACK and grounded hold');
      await stage('awaiting-authority');
      await page.mouse.up({button:'left'});
      const receipt = () => peer.sendPlay(Buffer.from([4,2]));
      if (abnormal) receipt(); else peer.sendPlay(update(0));
      await delay(110);
      assert.equal(await canvas.getAttribute('data-survival-dirt-stage'),'awaiting-authority');
      if (abnormal) peer.sendPlay(update(0)); else receipt();
      await stage('passage');
      await delay(150);
      assert.equal(peer.movement.length, init, 'held W across ordered ready draw must not replay');
      await page.keyboard.up('w');
      await page.keyboard.down('a');
      await delay(100);
      await page.keyboard.up('a');
      assert.equal(peer.movement.length, init,'out-of-lane controls do not write');
      allowWalk = true;
      await page.keyboard.down('w');
      try { await stage('gameplay-verified'); } finally { await page.keyboard.up('w'); }
      // The browser's rendered stage can precede delivery to the peer.
      // Require the same grounded crossing in the peer's own observations.
      await until(() => peer.movement.some(m => m.onGround && m.z < 7.76),
        'peer receives the grounded passage movement');
      const observing = status.locator('xpath=self::*[@data-state="observing"]');
      await observing.waitFor({timeout:4000});
      const heartbeat = async () => {
        const before = peer.keepAliveReplies;
        peer.keepAlive();
        await until(()=>peer.keepAliveReplies===before+1,'post-proof signed keepalive');
      };
      await heartbeat();
      assert.deepEqual(await page.evaluate(()=>leaseTimers.captured()), [15_000,315_000]);
      await page.evaluate(()=>leaseTimers.invoke(15_000)); // stale setup callback must be harmless
      await heartbeat();
      const count = peer.movement.length;
      const pose = await canvas.getAttribute('data-camera');
      await canvas.focus();
      await page.keyboard.down('w');
      await delay(150);
      await page.keyboard.up('w');
      await canvas.click({button:'left'});
      assert.equal(peer.movement.length,count);
      assert.equal(await canvas.getAttribute('data-camera'),pose,'camera frozen once proof is complete');
      assert.equal(await leave.isEnabled(), true);
      await leave.dispatchEvent('click');
      assert.equal(await status.getAttribute('data-state'),'observing','synthetic Leave must be ignored');
      await page.evaluate(()=>leaseTimers.advance(300_000));
      await heartbeat();
      assert.deepEqual(writes,['start1','swing','finish2']);
      assert.equal(connections,1);
      let expected = 'error';
      if (mode === '--lease-expiry') {
        await page.evaluate(()=>{ leaseTimers.advance(15_001); leaseTimers.invoke(315_000); });
      } else if (mode === '--unexpected-write') {
        // A normally expected fresh teleport ACK would be a new game write;
        // the post-play scope must retire before emitting even that ACK.
        peer.sendTeleport({position:[8.5,1,11.5]});
      } else if (abnormal) socket.terminate();
      else if (mode === '--unsolicited-clean') socket.close(1000);
      else {
        await leave.click();
        expected = 'closed';
      }
      await status.locator(`xpath=self::*[@data-state="${expected}"]`).waitFor({timeout:4000});
      assert.equal(await leave.isDisabled(), true);
      assert.equal(peer.teleportAcks, 0);
      assert.equal(connections, 1);
      if (expected === 'closed') {
        await until(()=>closeCode === 1000,'local WS normal Leave acknowledgment');
        assert.match(await status.textContent(), /Upstream closure was not verified/);
      }
      console.log('Scoped Dirt browser lease: real controls and signed keepalives, virtual deadline fence, only trusted Leave can confirm local closure. '+(mode??'trusted Leave'));
    }
    }
  } catch(error) {
    console.error('dirt snapshot',await canvas.evaluate(n=>({...n.dataset})),{writes, motion:peer?.movement.slice(-3),failures});
    throw error;
  } finally {
    await page.keyboard.up('w');
  }

} finally {
  await browser?.close();
  for(const wire of relay.clients)wire.terminate();
  await new Promise(ok=>relay.close(ok));
  await new Promise(ok=>server.close(ok));
  clearTimeout(watchdog);
}
