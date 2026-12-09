// Packaged Chromium Local Preview touch jump; independent loopback format-776 peer.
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
import { fixtureJumpChunk } from './jump-terrain-peer.mjs';

const host = '127.0.0.1';
const upstream = createServer((_req, response) => response.writeHead(404).end());
const relay = new WebSocketServer({ noServer: true, maxPayload: 4096, perMessageDeflate: false });
const sessions = [];
let faults = 0, adapter, browser, exited, lines;
const watchdog = setTimeout(() => {
  adapter?.kill('SIGKILL');
  console.error('Synthetic Local Preview touch jump exceeded its bounded deadline.');
  process.exit(1);
}, 52_000);
const quietName = Buffer.from('RadioFixture');
const standardName = Buffer.from('Radio');
upstream.on('upgrade', (req, socket, head) => {
  if (req.socket.remoteAddress !== host || req.headers.host !== `${host}:${upstream.address().port}` ||
      req.method !== 'GET' || req.url !== '/' || req.headers.cookie !== undefined ||
      req.headers.authorization !== undefined || sessions.length >= 3 || sessions.some(s => !s.closed)) {
    faults++;
    socket.destroy();
    return;
  }
  relay.handleUpgrade(req, socket, head, ws => {
    const record = {
      ws, closed:false, phase:'floor', walk:false, totalArcs:0, airborne:[], arc:[],
      arm() {
        assert.ok(this.phase === 'floor' || this.phase === 'landed');
        this.phase='armed';
        this.arc=[];
      },
      verifyArc() {
        assert.equal(this.phase,'landed');
        assert.ok(this.arc.length>=4);
        const peak=this.arc.reduce((winner,p,i)=>p.y>this.arc[winner].y?i:winner,0);
        assert.ok(peak>0 && peak<this.arc.length-2);
        assert.ok(this.arc[0].y>1.075 && this.arc[peak].y>=2.07 && this.arc[peak].y<=2.36);
        assert.ok(this.arc.slice(0,peak+1).every((p,i,a)=>i===0||p.y>=a[i-1].y-0.007));
        assert.ok(this.arc.slice(peak).every((p,i,a)=>i===0||p.y<=a[i-1].y+0.007));
        assert.ok(this.arc.slice(0,-1).every(p=>!p.onGround));
        assert.ok(this.arc.at(-1).onGround && Math.abs(this.arc.at(-1).y-1)<0.003);
      },
    };
    sessions.push(record);
    const peer = createDirectInteractivePeer({
      column:fixtureJumpChunk,
      validateMovement(sample) {
        const { x, y, z, onGround, collided }=sample;
        assert.ok(Math.abs(x-8.5)<0.003 && !collided, 'motion outside its verified fixture lane');
        if (record.walk) {
          assert.ok(z>=8 && z<=12.503 && Math.abs(y-1)<0.003 && onGround, 'walk is grounded only');
          return true;
        }
        assert.ok(Math.abs(z-12.5)<0.003, 'jump must keep unchanged X/Z');
        const floor=Math.abs(y-1)<0.003;
        assert.ok(floor || (!onGround && y>=1 && y<=2.36), 'invalid vertical pose');
        if (record.phase==='armed' && !floor) record.phase='flying';
        if (record.phase==='flying') {
          record.arc.push(sample);
          if (!floor) record.airborne.push(sample);
          if (floor && onGround) { record.phase='landed'; record.totalArcs++; }
        } else {
          assert.ok(floor && onGround,'off-floor packet without one fresh authorized press');
        }
        return true;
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

  const assets = new Set([url, ...['/local-preview.js', '/local-preview.css', '/pkg/radio_rust_web.js',
    '/pkg/radio_rust_web_bg.wasm', '/favicon.ico'].map(path => origin + path)]);
  const sockets = [];
  for (const mode of ['touch', 'desktop', 'contradictory']) {
    const prior = sessions.length;
    const isTouch = mode !== 'desktop';
    const context = await browser.newContext({ serviceWorkers:'block', viewport:{width:390,height:760},
      screen:{width:390,height:760}, hasTouch:isTouch, isMobile:isTouch });
    try {
      await context.addInitScript(mode => {
        Object.defineProperty(Navigator.prototype,'gpu',{ configurable:true,get:()=>undefined });
        if (mode === 'contradictory') {
          const actual=matchMedia.bind(window);
          globalThis.matchMedia = query => query === '(any-pointer: coarse)' ? {matches:false} : actual(query);
        }
        globalThis.jumpActivations = [];
        new MutationObserver(records => {
          for (const record of records) {
            if (record.target.id === 'game' && record.attributeName === 'data-touch-jump-active' &&
                jumpActivations.length < 128) jumpActivations.push([record.oldValue,
                  record.target.getAttribute(record.attributeName)]);
          }
        }).observe(document,{subtree:true,attributes:true,attributeOldValue:true,
          attributeFilter:['data-touch-jump-active']});
      }, mode);
      await context.route('**/*', route => {
        if(route.request().method()==='GET'&&assets.has(route.request().url())) return route.continue();
        faults++; return route.abort();
      });
      const page=await context.newPage();
      page.on('pageerror', error=>{ faults++; console.error(error); });
      page.on('websocket',socket=>{
        if(socket.url()!==origin.replace(/^http:/,'ws:')+'/local-direct-preview') faults++;
        sockets.push(socket.url());
      });
      const cdp=await context.newCDPSession(page);
      const touch=(type,touchPoints=[])=>cdp.send('Input.dispatchTouchEvent',{type,touchPoints});
      await page.goto(url);
      const status=page.locator('#local-preview-status'), canvas=page.locator('#game');
      const panel=page.locator('#fixture-touch-controls'), jump=page.locator('#fixture-touch-jump');
      const forward=page.locator('#fixture-touch-forward');
      const join=page.locator('#local-preview-join'), leave=page.locator('#local-preview-leave');
      const capabilities=await page.evaluate(()=>({touch:navigator.maxTouchPoints,
        coarse:matchMedia('(any-pointer: coarse)').matches}));
      if (mode==='touch') assert.ok(capabilities.touch>0&&capabilities.coarse);
      if (mode==='desktop') assert.deepEqual(capabilities,{touch:0,coarse:false});
      if (mode==='contradictory') assert.ok(capabilities.touch>0&&!capabilities.coarse);
      await join.click();
      await until(async()=>await status.getAttribute('data-state')==='active' &&
        await page.locator('#status').getAttribute('data-renderer')==='webgl2' &&
        Number(await canvas.getAttribute('data-vertices'))>0,9500,'No rendered preview');
      assert.equal(sockets.length,prior+1);
      assert.equal(sessions.length,prior+1);
      const record=sessions[prior], {peer}=record;
      await until(()=>peer.keepAliveReplies===1&&peer.chunkAcks===1,2500);
      const fence=async()=>{
        const expected=peer.keepAliveReplies+1;
        peer.keepAlive();
        await until(()=>peer.keepAliveReplies===expected,2500,'Signed Play heartbeat did not return.');
      };
      if (mode !== 'touch') {
        assert.equal(await jump.count(),0);
        assert.equal(await canvas.getAttribute('data-touch-jump-enabled'),null);
        assert.equal(await canvas.getAttribute('data-touch-jump-active'),null);
      } else {
        assert.equal(await panel.getAttribute('data-mode'),'readonly-preview');
        assert.equal(await panel.locator('button').count(),5);
        for (const id of ['forward','back','left','right']) {
          assert.equal(await panel.locator('#fixture-touch-'+id).count(),1);
        }
        assert.equal(await panel.locator('[id*=use], [id*=attack]').count(),0);
        const focus=async()=>{
          await canvas.focus();
          await until(()=>canvas.evaluate(node=>document.activeElement===node),1400);
        };
        const ready=async()=>until(async()=>await canvas.getAttribute('data-touch-jump-enabled')==='true' &&
          await canvas.getAttribute('data-grounded')==='true' && await jump.isEnabled(),3200,'Touch jump gate not ready');
        async function center(node,id=1) {
          await node.scrollIntoViewIfNeeded();
          const b=await node.boundingBox();
          assert.ok(b);
          const pt={x:Math.round(b.x+b.width/2),y:Math.round(b.y+b.height/2),id};
          assert.ok(pt.x>0&&pt.x<390&&pt.y>0&&pt.y<760, JSON.stringify(pt));
          assert.ok(await node.evaluate((element,{x,y})=>element.contains(document.elementFromPoint(x,y)),pt));
          return pt;
        }
        const held=()=>until(async()=>await jump.getAttribute('data-held')==='true',1300,'Trustworthy touch not armed');
        const released=()=>until(async()=>await jump.getAttribute('data-held')==='false',1800,'Touch candidate did not retire');
        const noArc=async(label)=>{
          await delay(150);
          await fence();
          assert.equal(record.airborne.length,0,label);
          assert.equal(await page.evaluate(()=>jumpActivations.some(v=>v.includes('true'))),false,label);
        };
        await focus();
        await ready();
        let point=await center(jump);
        await jump.evaluate((node, pt)=>{
          globalThis.lastTrustedJumpPointer=null;
          node.addEventListener('pointerdown',e=>{
            if(e.isTrusted&&e.pointerType==='touch') lastTrustedJumpPointer=e.pointerId;
          });
          for(const type of ['pointerdown','pointerup']) node.dispatchEvent(new PointerEvent(type,{
            pointerType:'touch',pointerId:32,isPrimary:true,button:0,buttons:type==='pointerdown'?1:0,
            clientX:pt.x,clientY:pt.y,bubbles:true}));
        },point);
        await noArc('synthetic event cannot jump');

        await touch('touchStart',[point]);
        await held();
        await touch('touchCancel');
        await released();
        await noArc('canceled pointer must not jump');

        point=await center(jump);
        await touch('touchStart',[point]);
        await held();
        // Move the captured pointer outside its original target before release.
        await touch('touchMove',[{...point,x:Math.max(5,point.x-105)}]);
        await touch('touchEnd');
        await released();
        await noArc('drag out must not jump');

        point=await center(jump);
        await touch('touchStart',[point]);
        await held();
        await jump.evaluate(node=>{
          if (!node.hasPointerCapture(lastTrustedJumpPointer)) throw Error('captured touch missing');
          node.releasePointerCapture(lastTrustedJumpPointer);
        });
        // The browser dispatches lostpointercapture when processing the next pointer event.
        await touch('touchMove',[{...point,x:point.x+1}]);
        await released();
        await touch('touchEnd');
        await noArc('loss of capture must not jump');

        point=await center(jump);
        await touch('touchStart',[point]);
        await held();
        const auxiliary={...point,id:2,x:Math.max(5,point.x-120)};
        await touch('touchStart',[point,auxiliary]);
        await touch('touchEnd');
        await released();
        await noArc('two contacts must not jump');

        point=await center(jump);
        await touch('touchStart',[point]);
        await held();
        await leave.focus();
        await until(async()=>await canvas.getAttribute('data-touch-jump-enabled')==='false',2000);
        await focus();
        await touch('touchEnd');
        await noArc('old contact must not rearm across focus');
        await ready();

        point=await center(jump);
        await touch('touchStart',[point]);
        await held();
        peer.sendTeleport({position:[8.5,1,12.5]});
        await until(()=>peer.teleportAcks===1,2400);
        await released();
        await touch('touchEnd');
        await noArc('old contact must not replay after authoritative position correction');
        await focus();
        await ready();

        point=await center(jump);
        await touch('touchStart',[point]);
        await held();
        // A held pointer is not a jump. Keep it held beyond multiple physics ticks.
        await delay(380);
        await fence();
        assert.equal(record.airborne.length,0);
        assert.equal(await canvas.getAttribute('data-touch-jump-active'),'false');
        record.arm();
        await touch('touchEnd');
        await until(()=>record.phase==='landed',4200,'Same-pointer release did not complete a stationary wire arc.');
        record.verifyArc();
        await until(async()=>await canvas.getAttribute('data-touch-jump-active')==='false' &&
          await canvas.getAttribute('data-grounded')==='true',2200);
        assert.ok(await page.evaluate(()=>jumpActivations.some(v=>v.includes('true'))));
        await fence();
        assert.equal(record.totalArcs,1);

        record.walk=true;
        const before=peer.movement.length;
        const direction=await center(forward,4);
        await touch('touchStart',[direction]);
        try {
          await until(()=>peer.movement.slice(before).some(p=>p.onGround&&p.z<12.31),2400,
            'Fresh D-pad touch after landing did not send grounded motion.');
        } finally { await touch('touchEnd'); }
        await fence();
      }
      await leave.click();
      await until(async()=>record.closed&&await status.getAttribute('data-state')==='closed',6800);
      assert.equal(sockets.length,prior+1);
      assert.equal(sessions.length,prior+1);
      assert.equal(faults,0);
    } finally { await context.close(); }
  }
  console.log('Packaged Local Preview Android-emulated touch: only a valid captured release jumps, one raw arc then grounded D-pad. Fake/cancel/drag/capture loss/multiple contacts/blur/correction and unsupported capabilities do not jump.');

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
