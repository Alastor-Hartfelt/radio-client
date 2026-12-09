// Packaged Local Preview explicit sound control; independent synthetic upstream, no real proxy.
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
  console.error('Synthetic Local Preview sound control exceeded its bounded deadline.');
  process.exit(1);
}, 40_000);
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
      req.headers.authorization !== undefined || sessions.length >= 2 || sessions.some(s => !s.closed)) {
    faults++;
    socket.destroy();
    return;
  }
  relay.handleUpgrade(req, socket, head, ws => {
    const record = { ws, closed: false, outgoing: [] };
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
        assert.ok(binary && bytes.length && record.outgoing.length < 256);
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
        peer.receive(bytes, binary); // Exact startup, ACKs, signed keepalive, or valid motion only.
      } catch {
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
function pigCue(seed) {
  const fields = Buffer.alloc(28);
  // Neutral position-bearing Sound, pig ambient index 1268+1; one original
  // synthesized cue at the camera, half volume and half playback rate.
  [68, 21, 100].forEach((coord, i) => fields.writeInt32BE(coord, i * 4));
  fields.writeFloatBE(0.5, 12);
  fields.writeFloatBE(0.5, 16);
  fields.writeBigInt64BE(BigInt(seed), 20);
  return Buffer.concat([Buffer.from([0x75, 0xf5, 0x09, 0x06]), fields]);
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
  const allowed = new Set([url, ...['/local-preview.js', '/local-preview.css', '/pkg/radio_rust_web.js',
    '/pkg/radio_rust_web_bg.wasm', '/favicon.ico'].map(path => origin + path)]);
  async function restrictedPage(options) {
    const page = await browser.newPage({ serviceWorkers: 'block', ...options });
    // This witness requires real WebGL2 pixels and an exact request set.
    await page.addInitScript(() => Object.defineProperty(navigator, 'gpu', {value: undefined}));
    await page.route('**/*', route => {
      if (route.request().method() === 'GET' && allowed.has(route.request().url())) return route.continue();
      faults++;
      return route.abort();
    });
    page.on('pageerror', () => { faults++; });
    return page;
  }
  const page = await restrictedPage({ viewport: { width: 1100, height: 760 } });
  page.setDefaultTimeout(3000);
  let sockets = 0;
  page.on('websocket', ws => {
    if (ws.url() !== wsUrl) faults++;
    sockets++;
  });
  await page.addInitScript(() => {
    const counts = { contexts: 0, buffers: 0, closes: 0, starts: [], stops: 0 };
    const native = window.AudioContext;
    const instrument = (prototype, method, observe) => {
      const original = prototype[method];
      prototype[method] = function (...args) {
        const result = Reflect.apply(original, this, args);
        observe(this, args, result);
        return result;
      };
    };
    instrument(native.prototype, 'createBuffer', () => { counts.buffers++; });
    instrument(native.prototype, 'close', () => { counts.closes++; });
    instrument(AudioBufferSourceNode.prototype, 'start', node => {
      const buffer = node.buffer;
      if (!buffer || counts.starts.length >= 16) return;
      const samples = buffer.getChannelData(0);
      let peak = 0, nonzero = 0;
      for (const value of samples) {
        if (value !== 0) nonzero++;
        peak = Math.max(peak, Math.abs(value));
      }
      counts.starts.push({ frames: buffer.length, channels: buffer.numberOfChannels, hz: buffer.sampleRate,
        nonzero, peak, rate: node.playbackRate.value, audioState: node.context.state });
    });
    instrument(AudioScheduledSourceNode.prototype, 'stop', () => { counts.stops++; });
    window.AudioContext = new Proxy(native, {
      construct(target, args, newTarget) {
        const context = Reflect.construct(target, args, newTarget);
        counts.contexts++;
        return context;
      },
    });
    globalThis.previewAudioEvidence = counts;
  });
  await page.goto(url);
  const toggle = page.locator('#fixture-audio');
  const canvas = page.locator('#game');
  const join = page.locator('#local-preview-join'), leave = page.locator('#local-preview-leave');
  const attached = (selector, timeout = 4500) => page.locator(selector).waitFor({ state: 'attached', timeout });
  const evidence = () => page.evaluate(() => previewAudioEvidence);
  const pressed = async state => {
    await attached(`#fixture-audio[aria-pressed="${state}"]`);
    await page.getByRole('button', { name: state ? 'Disable preview sound' : 'Enable preview sound', exact: true })
      .waitFor({ state: 'visible', timeout: 2500 });
  };
  async function start(expected) {
    await join.click();
    await attached('#local-preview-status[data-state=active]', 8500);
    assert.equal(sockets, expected);
    assert.equal(sessions.length, expected);
    assert.equal(await page.locator('#status').getAttribute('data-renderer'), 'webgl2');
    assert.ok(Number(await canvas.getAttribute('data-vertices')) > 0);
    await pressed(false);
    assert.match(await toggle.textContent(), /enable preview sound/i);
    await canvas.focus();
    await attached('#game[data-grounded=true]');
    const record = sessions[expected - 1];
    await until(() => record.peer.chunkAcks === 1 && record.peer.keepAliveReplies === 1, 2300);
    return record;
  }
  async function heartbeat(record) {
    const expected = record.peer.keepAliveReplies + 1;
    record.peer.keepAlive();
    await until(() => record.peer.keepAliveReplies === expected, 2200);
  }
  // Two real browser rendering turns, not a replacement clock. Cues already
  // ordered through the signed heartbeat must have had a chance to drain.
  const draws = () => page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  const fence = async record => { await heartbeat(record); await draws(); };
  const assertCue = ({ frames, channels, hz, nonzero, peak, rate, audioState }) => {
    assert.equal(frames, 4851);
    assert.equal(channels, 1);
    assert.equal(hz, 22050);
    assert.ok(nonzero > 4000 && peak > 0.1 && peak < 1);
    assert.equal(rate, 0.5);
    assert.equal(audioState, 'running');
  };

  await attached('#local-preview-status[data-state=idle]');
  assert.equal(await toggle.count(), 0);
  const first = await start(1);
  await fence(first); // Initial grounded pose may legitimately precede the audio proof.
  const outboundBaseline = first.outgoing.length;
  const eye = await canvas.getAttribute('data-camera');
  first.peer.sendPlay(pigCue(101));
  await toggle.dispatchEvent('click');
  await fence(first);
  await pressed(false);
  assert.deepEqual(await evidence(), { contexts: 0, buffers: 0, closes: 0, starts: [], stops: 0 });

  await toggle.click();
  await pressed(true);
  await fence(first);
  assert.equal((await evidence()).contexts, 1);
  assert.equal((await evidence()).starts.length, 0, 'a cue received while muted must not replay');
  await toggle.dispatchEvent('click');
  assert.equal(await toggle.getAttribute('aria-pressed'), 'true');
  assert.equal((await evidence()).closes, 0);

  first.peer.sendPlay(pigCue(102));
  await until(async () => (await evidence()).starts.length === 1, 2300);
  assertCue((await evidence()).starts[0]);
  await toggle.click();
  await pressed(false);
  assert.match(await toggle.textContent(), /enable preview sound/i);
  await until(async () => {
    const observed = await evidence();
    return observed.stops === 1 && observed.closes === 1;
  }, 2200);

  first.peer.sendPlay(pigCue(103));
  first.peer.sendPlay(pigCue(104));
  await fence(first);
  let audio = await evidence();
  assert.equal(audio.starts.length, 1);
  assert.equal(audio.buffers, 1);
  await toggle.click();
  await pressed(true);
  await fence(first);
  assert.equal((await evidence()).starts.length, 1, 'mute must not defer later playback');
  first.peer.sendPlay(pigCue(105));
  await until(async () => (await evidence()).starts.length === 2, 2300);
  assertCue((await evidence()).starts[1]);
  assert.equal(await canvas.getAttribute('data-camera'), eye);
  await heartbeat(first);
  assert.ok(first.outgoing.slice(outboundBaseline).every(id => id === 0x1c));

  // Leave must stop the second voice and close its context, without claiming
  // that the separately owned upstream WebSocket closed normally.
  await leave.click();
  await attached('#local-preview-status[data-state=closed]', 6500);
  await until(() => first.closed, 2000);
  audio = await evidence();
  assert.deepEqual([audio.contexts, audio.buffers, audio.starts.length, audio.stops, audio.closes], [2, 2, 2, 2, 2]);
  await attached('#local-preview-status[data-can-join=true]', 6500);
  assert.equal(sockets, 1);
  const second = await start(2);
  second.peer.sendPlay(pigCue(106));
  await fence(second);
  await pressed(false);
  assert.deepEqual(await evidence(), audio);
  await leave.click();
  await attached('#local-preview-status[data-state=closed]', 6500);
  await until(() => second.closed, 2000);
  assert.equal(sockets, 2);
  assert.equal(sessions.length, 2);
  assert.equal(faults, 0);
  console.log('Synthetic Local Preview: real bounded original audio only after trusted opt-in; Mute and Leave stop it, fresh Join stays off.');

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
