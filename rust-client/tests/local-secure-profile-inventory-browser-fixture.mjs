// Owned, no-egress Chromium proof of passive readbacks under strict HTTPS CSP.
import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {createHash, X509Certificate} from 'node:crypto';
import {once} from 'node:events';
import {mkdtempSync, readFileSync, rmSync} from 'node:fs';
import {createServer} from 'node:https';
import {tmpdir} from 'node:os';
import {join as pathJoin} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {chromium} from 'playwright';
import {WebSocketServer} from 'ws';
import {createDirectInteractivePeer} from './direct-interactive-peer.mjs';

const host = '127.0.0.1';
const verifyRejoin = process.argv.includes('--rejoin');
const verifyUnsolicited = process.argv.includes('--unsolicited-close');
assert.ok(!verifyRejoin || !verifyUnsolicited);
const tmp = mkdtempSync(pathJoin(tmpdir(), 'radio-secure-passive-'));
const keyPath = pathJoin(tmp, 'key.pem'), certPath = pathJoin(tmp, 'cert.pem');
execFileSync('openssl', ['req','-new','-x509','-newkey','rsa:2048','-nodes','-keyout',keyPath,
  '-out',certPath,'-subj','/CN=127.0.0.1','-addext','subjectAltName=IP:127.0.0.1','-days','1'], {stdio:'ignore'});
const cert = readFileSync(certPath);
const pin = createHash('sha256').update(new X509Certificate(cert).publicKey.export({type:'spki',format:'der'})).digest('base64');
const pagePath = '/local-secure-profile.html';
const assets = new Map([[pagePath,'text/html'],['/local-secure-profile.js','text/javascript'],
  ['/local-creative-roundtrip.css','text/css'],['/pkg/radio_rust_web.js','text/javascript'],
  ['/pkg/radio_rust_web_bg.wasm','application/wasm']]);
const upstream = createServer({key:readFileSync(keyPath),cert,minVersion:'TLSv1.3'}, (req, res) => {
  if(req.url==='/favicon.ico') return res.writeHead(204).end();
  if(req.method!=='GET'|| !assets.has(req.url)) return res.writeHead(404).end();
  res.writeHead(200, {'content-type':assets.get(req.url), 'content-security-policy':
    "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; connect-src 'self' wss://127.0.0.1:"+upstream.address().port+"; img-src 'self'; base-uri 'none'"});
  res.end(readFileSync(new URL('../site'+req.url, import.meta.url)));
});
const relay = new WebSocketServer({noServer:true,maxPayload:4096,perMessageDeflate:false});
const sessions = [];
let faults = 0, browser;
const watchdog = setTimeout(() => process.exit(1), 35_000);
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
      req.method !== 'GET' || req.url !== '/local-direct-secure-profile' || req.headers.cookie !== undefined ||
      req.headers.authorization !== undefined || sessions.length >= (verifyRejoin ? 2 : 1) || sessions.some(s => !s.closed)) {
    faults++;
    socket.destroy();
    return;
  }
  relay.handleUpgrade(req, socket, head, ws => {
    const record = { ws, closed: false, readies: 0, outgoing: [], allowedReadies: 0, batches: 0, allowedBatches: 0 };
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
        assert.ok(binary && bytes.length);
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
        if (peer.complete && bytes[0] === 0x2c) {
          assert.deepEqual(bytes, Buffer.from([0x2c]));
          assert.ok(record.readies < record.allowedReadies, 'premature or duplicate player loaded');
          record.readies++;
        } else if (peer.complete && bytes[0] === 0x0b && peer.chunkAcks === 1) {
          assert.deepEqual(bytes, Buffer.from([0x0b, 0x40, 0x80, 0, 0]));
          assert.ok(record.batches < record.allowedBatches, 'unexpected second batch receipt');
          record.batches++;
        } else peer.receive(bytes, binary); // Exact startup, ACKs, signed keepalive, or valid motion only.
      } catch (error) {
        console.error(error);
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
const loadStart = Buffer.from([0x26, 13, 0, 0, 0, 0]);
function health(h, food, saturation) {
  const buffer = Buffer.alloc(10);
  buffer[0] = 0x68;
  buffer.writeFloatBE(h, 1);
  buffer[5] = food;
  buffer.writeFloatBE(saturation, 6);
  return buffer;
}
function xp(progress, level, total) {
  const buffer = Buffer.alloc(7);
  buffer[0] = 0x67;
  buffer.writeFloatBE(progress, 1);
  buffer[5] = level;
  buffer[6] = total;
  return buffer;
}

const full = (revision, slots) => Buffer.concat([Buffer.from([0x12,0,revision,46]),
  ...Array.from({length:46}, (_,i) => slots.get(i) ?? Buffer.from([0])), Buffer.from([0])]);
const held = i => Buffer.from([0x69,i]);
const oneStone=Buffer.from([1,1,0,0]), oneDirt=Buffer.from([1,55,0,0]);
try {
  upstream.listen(0,host);
  await once(upstream,'listening');
  const origin = `https://${host}:${upstream.address().port}`;
  browser=await chromium.launch({timeout:8000,args:[
    '--ignore-certificate-errors-spki-list='+pin,
    '--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1',
    '--disable-background-networking','--disable-component-update','--disable-quic',
    '--use-angle=swiftshader','--enable-unsafe-swiftshader','--ignore-gpu-blocklist']});
  const page=await browser.newPage({serviceWorkers:'block'});
  page.setDefaultTimeout(3500);
  await page.route('**/*',route=>{
    const url=new URL(route.request().url());
    if(url.origin===origin&&(assets.has(url.pathname)||url.pathname==='/favicon.ico'))return route.continue();
    ++faults;return route.abort();
  });
  await page.addInitScript(()=>{
    globalThis.fixtureCspViolations=[];
    addEventListener('securitypolicyviolation',event=>fixtureCspViolations.push([event.effectiveDirective,event.blockedURI]));
  });
  page.on('pageerror', error=>{console.error(error);++faults;});
  const inventory=page.locator('#local-preview-inventory');
  const panel=inventory.locator('#fixture-readonly-inventory');
  const vitals=page.locator('#local-preview-vitals');
  const status=page.locator('#local-session-status');
  const join=page.locator('#local-join');
  await page.goto(origin+pagePath);
  await until(async()=>!(await join.isDisabled()),3000);
  assert.equal(sessions.length,0);
  assert.equal(await inventory.isHidden(),true);
  assert.equal(await vitals.isHidden(),true);
  await join.click();
  await until(()=>sessions[0]?.peer.chunkAcks===1&&sessions[0]?.peer.keepAliveReplies===1,4500);
  const record=sessions[0], peer=record.peer;
  peer.sendPlay(full(1,new Map([[36,oneStone],[37,oneDirt]])));
  peer.sendPlay(held(1));
  peer.sendPlay(health(14.5,13,3.5));
  peer.sendPlay(xp(.25,7,55));
  const heartbeat=async()=>{
    const expected=peer.keepAliveReplies+1;
    peer.keepAlive();
    await until(()=>peer.keepAliveReplies===expected,2500);
    await page.evaluate(()=>new Promise(done=>requestAnimationFrame(()=>requestAnimationFrame(done))));
  };
  await heartbeat();
  assert.equal(record.readies,0);
  assert.equal(await inventory.isHidden(),true);
  assert.equal(await vitals.isHidden(),true);
  record.allowedReadies++;
  peer.sendPlay(loadStart);
  await until(()=>record.readies===1,4000);
  await heartbeat(); // Secure admission requires a signed post-load reply.
  await status.and(page.locator('[data-state=active]')).waitFor({state:'attached'});
  assert.equal(await page.locator('#status').getAttribute('data-renderer'),'webgl2');
  await vitals.waitFor({state:'visible'});
  assert.equal(await vitals.locator('#local-preview-health dd').textContent(),'14.5');
  assert.equal(await vitals.locator('#local-preview-food dd').textContent(),'13 / 20');
  assert.equal(await vitals.locator('#local-preview-xp dd').textContent(),'Level 7 · 25% progress');
  await inventory.locator('summary').click();
  await panel.waitFor({state:'visible'});
  const selection=panel.locator('[aria-current=true]');
  assert.equal(await selection.textContent(),'Slot 2: 1 item');
  assert.equal(await panel.locator('[style],button,a,input,select,textarea,[tabindex]').count(),0);
  assert.equal(await panel.evaluate(node=>getComputedStyle(node).pointerEvents),'none');
  const noWritesAfter=record.outgoing.length;
  await page.keyboard.press('Digit1');
  await heartbeat();
  assert.equal(await selection.textContent(),'Slot 2: 1 item');
  peer.sendPlay(Buffer.from([0x12,1,2,0,0]));
  await heartbeat();
  await panel.waitFor({state:'detached'});
  assert.equal(await vitals.locator('#local-preview-health dd').textContent(),'14.5');
  peer.sendPlay(full(3,new Map([[45,oneStone]])));
  await heartbeat();
  assert.equal(await panel.count(),0);
  peer.sendPlay(held(0));
  await panel.waitFor({state:'visible'});
  assert.match(await panel.textContent(),/Offhand: 1 item/);
  assert.ok(record.outgoing.slice(noWritesAfter).every(id=>id===0x1c));
  assert.deepEqual(await page.evaluate(()=>fixtureCspViolations.filter(([directive])=>directive==='style-src-attr')),[]);
  if (verifyUnsolicited) {
    record.ws.close(1000);
    await status.and(page.locator('[data-state=error]')).waitFor({state:'attached'});
    await until(()=>record.closed,1000);
    await inventory.waitFor({state:'hidden'});
    await vitals.waitFor({state:'hidden'});
    await delay(1100);
    assert.equal(await join.isDisabled(),true);
    assert.equal(await panel.count(),0);
    assert.equal(await page.evaluate(async()=>{
      const bindings=await import('/pkg/radio_rust_web.js');
      return bindings.can_rejoin_local_secure_profile();
    }),false);
    assert.equal(sessions.length,1);
    assert.equal(faults,0);
    console.log('An unsolicited normal WebSocket close does not earn another Join or preserve readbacks.');
  } else {
  await page.locator('#local-leave').click();
  await status.and(page.locator('[data-state=closed]')).waitFor({state:'attached'});
  await until(()=>record.closed,1000);
  await inventory.waitFor({state:'hidden'});
  await vitals.waitFor({state:'hidden'});
  assert.equal(await panel.count(),0);
  assert.equal(faults,0);
  if (verifyRejoin) {
    assert.equal(await join.isDisabled(),true);
    await join.dispatchEvent('click');
    assert.equal(sessions.length,1);
    await until(async()=>!(await join.isDisabled()),3500);
    assert.equal(await join.textContent(),'Rejoin owned local profile');
    assert.equal(sessions.length,1);  // Waiting never opens a transport.
    await join.dispatchEvent('click');
    assert.equal(sessions.length,1);
    await join.click();
    await until(()=>sessions[1]?.peer.chunkAcks===1&&sessions[1]?.peer.keepAliveReplies===1,4500);
    const next=sessions[1];
    assert.equal(await vitals.isHidden(),true);
    assert.equal(await panel.count(),0);
    assert.equal(await inventory.evaluate(node=>node.open),false);
    next.allowedReadies++;
    next.peer.sendPlay(loadStart);
    await until(()=>next.readies===1,4000);
    next.peer.keepAlive();
    await until(()=>next.peer.keepAliveReplies===2,2500);
    await status.and(page.locator('[data-state=active]')).waitFor({state:'attached'});
    assert.equal(await vitals.isHidden(),true);
    next.peer.sendPlay(full(1,new Map([[36,oneStone]])));
    next.peer.sendPlay(held(0));
    await inventory.locator('summary').click();
    await panel.waitFor({state:'visible'});
    assert.equal(await panel.locator('[aria-current=true]').textContent(),'Slot 1: 1 item');
    assert.equal(await panel.locator('#fixture-readonly-equipment li').last().textContent(),'Offhand: empty');
    await page.locator('#local-leave').click();
    await status.and(page.locator('[data-state=closed]')).waitFor({state:'attached'});
    await until(()=>next.closed,1000);
    await delay(1100);
    assert.equal(await join.isDisabled(),true);
    await join.dispatchEvent('click');
    assert.equal(sessions.length,2);
    assert.equal(faults,0);
    console.log('Same document manually rejoined: two serial native-shaped authorities, stale rows retired, no third owner.');
  }
  console.log('Pinned HTTPS Chromium: signed frame gates independent vitals and current authoritative passive inventory; no optional writes, both retire on Leave.');
  }
} finally {
  clearTimeout(watchdog);
  await browser?.close();
  for (const {ws} of sessions) ws.terminate();
  relay.close();
  await new Promise(resolve=>upstream.close(resolve));
  rmSync(tmp,{recursive:true,force:true});
}
