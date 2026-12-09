// Packaged Chromium Local Preview desktop jump; independent loopback format-776 peer.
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
  console.error('Synthetic Local Preview desktop jump exceeded its bounded deadline.');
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
  for (const mode of ['desktop', 'touch', 'contradictory']) {
    const prior = sessions.length;
    const desktop = mode === 'desktop';
    const context = await browser.newContext({ serviceWorkers:'block', viewport:{width:920,height:720},
      hasTouch:mode === 'touch', isMobile:mode === 'touch' });
    try {
      await context.addInitScript(mode => {
        Object.defineProperty(Navigator.prototype,'gpu',{ configurable:true,get:()=>undefined });
        if (mode === 'contradictory') {
          const actual = matchMedia.bind(window);
          // Touch count remains zero but CSS says a coarse pointer also exists.
          globalThis.matchMedia = query => query === '(any-pointer: coarse)'
            ? {matches:true} : actual(query);
        }
        globalThis.desktopJumpSamples = [];
        new MutationObserver(records => {
          for (const record of records) {
            if (record.target.id === 'game' && record.attributeName === 'data-desktop-jump-active') {
              // Capture transient true even if another update occurs before delivery.
              const old = record.oldValue;
              const now = record.target.getAttribute(record.attributeName);
              if (desktopJumpSamples.length < 128) desktopJumpSamples.push([old, now]);
            }
          }
        }).observe(document,{subtree:true,attributes:true,attributeOldValue:true,
          attributeFilter:['data-desktop-jump-active']});
      }, mode);
      await context.route('**/*', route => {
        if(route.request().method()==='GET' && assets.has(route.request().url())) return route.continue();
        faults++;
        return route.abort();
      });
      const page = await context.newPage();
      page.on('pageerror', error => { faults++; console.error(error); });
      page.on('websocket', socket => {
        if (socket.url() !== origin.replace(/^http:/,'ws:') + '/local-direct-preview') faults++;
        sockets.push(socket.url());
      });
      await page.goto(url);
      const status=page.locator('#local-preview-status'), canvas=page.locator('#game');
      const join=page.locator('#local-preview-join'), leave=page.locator('#local-preview-leave');
      const summary=page.locator('#local-preview-inventory > summary');
      const cdp = await context.newCDPSession(page);
      const raw = (type, extra={}) => cdp.send('Input.dispatchKeyEvent', {
        type, key:' ', code:'Space', windowsVirtualKeyCode:32, nativeVirtualKeyCode:32, ...extra,
      });
      const fast = (extra={}) => Promise.all([raw('rawKeyDown',extra),raw('keyUp',extra)]);
      const capabilities=await page.evaluate(()=>({ touch:navigator.maxTouchPoints,
        fine:matchMedia('(hover: hover) and (pointer: fine)').matches,
        coarse:matchMedia('(any-pointer: coarse)').matches }));
      if (desktop) assert.deepEqual(capabilities,{touch:0,fine:true,coarse:false});
      if (mode==='touch') assert.ok(capabilities.touch>0&&capabilities.coarse);
      if (mode==='contradictory') assert.deepEqual(capabilities,{touch:0,fine:true,coarse:true});
      await join.click();
      await until(async () => await status.getAttribute('data-state')==='active' &&
        await page.locator('#status').getAttribute('data-renderer')==='webgl2' &&
        Number(await canvas.getAttribute('data-vertices'))>0, 9500, 'No rendered Local Preview');
      assert.equal(sockets.length,prior+1);
      assert.equal(sessions.length,prior+1);
      const record=sessions[prior], {peer}=record;
      const fence=async()=>{
        const expected=peer.keepAliveReplies+1;
        peer.keepAlive();
        await until(()=>peer.keepAliveReplies===expected,2500,'Signed Play heartbeat did not return.');
      };
      const focusCanvas=async()=>{
        await canvas.scrollIntoViewIfNeeded();
        await canvas.focus();
        await until(()=>canvas.evaluate(node=>document.activeElement===node),2000);
      };
      const desktopReady=async()=>until(async () =>
        await canvas.getAttribute('data-desktop-jump-enabled')==='true' &&
        await canvas.getAttribute('data-grounded')==='true', 3000, 'Desktop jump gate not ready.');
      await until(()=>peer.keepAliveReplies===1 && peer.chunkAcks===1,2500);
      await focusCanvas();
      if (!desktop) {
        assert.equal(await canvas.getAttribute('data-desktop-jump-enabled'),null);
        assert.equal(await canvas.getAttribute('data-desktop-jump-active'),null);
        await fast();
        await page.keyboard.down('Space');
        try { await delay(220); } finally { await page.keyboard.up('Space'); }
        await fence();
        assert.equal(await canvas.getAttribute('data-desktop-jump-enabled'),null);
        assert.equal(await canvas.getAttribute('data-desktop-jump-active'),null);
        assert.equal(record.airborne.length,0);
      } else {
        await desktopReady();
        assert.equal(await canvas.getAttribute('data-desktop-jump-active'),'false');
        await canvas.evaluate(node=>{
          globalThis.previewSpaceEvents=[];
          for(const kind of ['keydown','keyup']) node.addEventListener(kind,e=>{
            if(e.code==='Space' && previewSpaceEvents.length<64)
              previewSpaceEvents.push({kind,trusted:e.isTrusted,repeat:e.repeat,modified:e.ctrlKey||e.altKey||e.shiftKey||e.metaKey});
          });
        });
        await canvas.evaluate(node=>{
          for(const kind of ['keydown','keyup']) node.dispatchEvent(
            new KeyboardEvent(kind,{key:' ',code:'Space',bubbles:true}));
        });
        await fast({modifiers:2}); // Control+Space
        // Space can activate the focused disclosure, but never the game jump.
        await summary.focus();
        await until(async()=>await canvas.getAttribute('data-desktop-jump-enabled')==='false',2300);
        await page.keyboard.press('Space');
        await focusCanvas();
        await desktopReady();
        await raw('rawKeyDown',{autoRepeat:true}); // orphaned repeat is never a press
        await raw('keyUp');
        await delay(220);
        await fence();
        assert.equal(record.airborne.length,0,'fake, modified, unfocused or repeated key moved off ground');
        assert.equal(await page.evaluate(()=>desktopJumpSamples.some(sample=>sample.includes('true'))),false);
        assert.ok((await page.evaluate(()=>previewSpaceEvents)).some(e=>!e.trusted));
        assert.ok((await page.evaluate(()=>previewSpaceEvents)).some(e=>e.trusted&&e.modified));
        assert.ok((await page.evaluate(()=>previewSpaceEvents)).some(e=>e.trusted&&e.repeat));

        record.arm();
        await fast(); // No timer or RAF barrier between genuine down/up.
        await until(()=>record.phase==='landed',4200,'Fast trusted Space did not make one full wire arc.');
        record.verifyArc();
        await until(async () => await canvas.getAttribute('data-desktop-jump-active')==='false' &&
          await canvas.getAttribute('data-grounded')==='true',2200);
        assert.ok(await page.evaluate(()=>desktopJumpSamples.some(sample=>sample.includes('true'))));
        await fence();

        // A completely fresh press is legal on the floor. Holding it through
        // landing, repeats, and then blur+refocus cannot start a third flight.
        record.arm();
        await page.keyboard.down('Space');
        try {
          await until(()=>record.phase==='flying',2600);
          await page.keyboard.down('Space');
          await until(()=>record.phase==='landed',4000);
          record.verifyArc();
          await page.keyboard.down('Space');
          await summary.focus();
          await until(async()=>await canvas.getAttribute('data-desktop-jump-enabled')==='false',2300);
          await focusCanvas();
          await desktopReady();
          await page.keyboard.down('Space');
          await delay(390);
          await fence();
        } finally { await page.keyboard.up('Space'); }
        assert.equal(record.totalArcs,2);
        assert.equal(await canvas.getAttribute('data-desktop-jump-active'),'false');
        record.walk=true;
        const motion=peer.movement.length;
        await page.keyboard.down('w');
        try {
          await until(()=>peer.movement.slice(motion).some(p=>p.onGround&&p.z<12.31),2400,
            'Fresh trusted W after landing did not send grounded motion.');
        } finally { await page.keyboard.up('w'); }
        await fence();
      }
      await leave.click();
      await until(async()=>record.closed&&await status.getAttribute('data-state')==='closed',6800);
      assert.equal(sockets.length,prior+1);
      assert.equal(sessions.length,prior+1);
      assert.equal(faults,0);
    } finally { await context.close(); }
  }
  console.log('Packaged Local Preview desktop jump: trusted quick-tap/held arcs, raw grounded rise/descent/landing and fresh W; fake, modified, orphan repeat, blurred, touch and contradictory inputs never jump.');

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
