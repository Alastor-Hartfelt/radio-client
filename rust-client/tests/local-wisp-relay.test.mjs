import assert from 'node:assert/strict';
import { once } from 'node:events';
import { createConnection, createServer } from 'node:net';
import { test } from 'node:test';
import { setTimeout as delay } from 'node:timers/promises';
import { WebSocket } from 'ws';
import { MAX_WISP_DATA_BYTES, startLocalWispRelay } from './local-wisp-relay.mjs';

const HOST = '127.0.0.1';
const ORIGIN_PORT = 32123;
const ORIGIN = 'http://127.0.0.1:32123';
const GREETING = Buffer.from([3, 0, 0, 0, 0, 0, 0, 0, 0]);
const GRANT = Buffer.from([3, 1, 0, 0, 0, 1, 0, 0, 0]);

function connectFrame(host = 'radio-fixture.invalid', port = 25565, type = 1, stream = 1) {
  const head = Buffer.from([1, 0, 0, 0, 0, type, 0, 0]);
  head.writeUInt32LE(stream, 1);
  head.writeUInt16LE(port, 6);
  return Buffer.concat([head, Buffer.from(host)]);
}

function dataFrame(bytes, stream = 1) {
  const head = Buffer.from([2, 0, 0, 0, 0]);
  head.writeUInt32LE(stream, 1);
  return Buffer.concat([head, Buffer.from(bytes)]);
}

async function deadline(promise, label) {
  let timer;
  try {
    return await Promise.race([promise, new Promise((_, reject) => {
      timer = setTimeout(() => reject(new Error(label)), 2500);
    })]);
  } finally {
    clearTimeout(timer);
  }
}

async function backend(t, onData, allowHalfOpen = false) {
  const sockets = new Set();
  const arrivals = [];
  const server = createServer({ allowHalfOpen }, socket => {
    arrivals.push(socket);
    sockets.add(socket);
    socket.on('error', () => {});
    socket.on('close', () => sockets.delete(socket));
    socket.on('data', chunk => onData?.(socket, chunk));
  });
  server.listen(0, HOST);
  await once(server, 'listening');
  t.after(() => new Promise(resolve => {
    for (const socket of sockets) socket.destroy();
    server.close(resolve);
  }));
  return { port: server.address().port, arrivals, sockets };
}

async function relay(t, peer, options = {}) {
  const instance = await startLocalWispRelay({ backendPort: peer.port, originPort: ORIGIN_PORT, ...options });
  t.after(() => instance.close());
  return instance;
}

function connect(t, url, options = {}) {
  const messages = [];
  const ws = new WebSocket(url, { origin: ORIGIN, ...options });
  const errors = [];
  ws.on('error', error => errors.push(error));
  ws.on('message', (message, binary) => {
    assert.equal(binary, true);
    messages.push(message);
  });
  const close = new Promise(resolve => ws.on('close', (code, reason) => resolve([code, reason])));
  t.after(() => ws.terminate());
  return {
    ws, errors, close,
    async next(predicate = () => true) {
      const until = Date.now() + 2500;
      while (Date.now() < until) {
        const index = messages.findIndex(predicate);
        if (index !== -1) return messages.splice(index, 1)[0];
        await delay(2);
      }
      throw new Error('timed out waiting for Wisp message');
    },
  };
}

async function openStream(t, local) {
  const client = connect(t, local.url);
  assert.deepEqual(await client.next(), GREETING);
  client.ws.send(connectFrame());
  assert.deepEqual(await client.next(), GRANT);
  return client;
}

test('loopback-only relay preserves bidirectional TCP byte order and orderly EOF', async t => {
  const seen = [];
  const peer = await backend(t, (socket, chunk) => {
    seen.push(Buffer.from(chunk));
    socket.write(chunk);
  });
  const local = await relay(t, peer);
  assert.match(local.url, /^ws:\/\/127\.0\.0\.1:\d+\/local-wisp-v1\/$/);
  const client = await openStream(t, local);
  assert.equal(peer.arrivals.length, 1);
  assert.equal(peer.arrivals[0].remoteAddress, HOST);

  const chunks = [Buffer.from('synthetic-byte-stream'), Buffer.alloc(MAX_WISP_DATA_BYTES, 0x5a)];
  for (const chunk of chunks) {
    client.ws.send(dataFrame(chunk));
    const echoes = [];
    let bytes = 0;
    await deadline((async () => {
      while (bytes < chunk.length) {
        const data = await client.next(packet => packet[0] === 2);
        assert.equal(data.readUInt32LE(1), 1);
        assert.ok(data.length <= MAX_WISP_DATA_BYTES + 5);
        echoes.push(data.subarray(5));
        bytes += data.length - 5;
      }
    })(), 'missing ordered TCP echo');
    assert.deepEqual(Buffer.concat(echoes), chunk);
    assert.deepEqual(await client.next(packet => packet[0] === 3), GRANT);
  }
  assert.deepEqual(Buffer.concat(seen), Buffer.concat(chunks));
  peer.arrivals[0].end();
  assert.deepEqual(await client.next(), Buffer.from([4, 1, 0, 0, 0, 2]));
  assert.equal((await deadline(client.close, 'EOF close'))[0], 1000);
});

test('voluntary Wisp close keeps TCP alive for an acknowledged last write and delayed inbound tail', async t => {
  const last = Buffer.from('last accepted synthetic write');
  const seen = [];
  const peer = await backend(t, (_socket, chunk) => seen.push(Buffer.from(chunk)), true);
  const local = await relay(t, peer);
  const client = await openStream(t, local);
  client.ws.send(dataFrame(last));
  assert.deepEqual(await client.next(), GRANT);
  const socket = peer.arrivals[0];
  let sawFin = false;
  const socketErrors = [];
  socket.on('error', error => socketErrors.push(error.code));
  socket.once('end', () => {
    sawFin = true;
    // Legal TCP half-close: the peer has finished reading but has a final
    // payload to send. The Wisp client already closed, so only drain it.
    setTimeout(() => { if (!socket.destroyed) socket.end(Buffer.alloc(64 * 1024, 0x5a)); }, 20);
  });
  const tcpClosed = new Promise(resolve => socket.once('close', resolve));
  const lateWisp = [];
  client.ws.on('message', bytes => lateWisp.push(bytes));
  client.ws.send(Buffer.from([4, 1, 0, 0, 0, 2]), () => client.ws.close(1000));
  assert.equal((await deadline(client.close, 'client WS close'))[0], 1000);
  assert.deepEqual(await deadline(local.waitForIdle(), 'bounded TCP drain'), { orderlyTcp: true });
  assert.equal(await deadline(tcpClosed, 'peer TCP close'), false);
  assert.ok(sawFin);
  assert.deepEqual(Buffer.concat(seen), last);
  assert.deepEqual(lateWisp, []);
  assert.deepEqual(socketErrors, []);
});

test('a remote TCP reset during voluntary drain is not reported as orderly', async t => {
  const peer = await backend(t, undefined, true);
  const local = await relay(t, peer);
  const client = await openStream(t, local);
  const socket = peer.arrivals[0];
  let reset = false;
  socket.once('end', () => {
    reset = true;
    socket.resetAndDestroy();
  });
  client.ws.send(Buffer.from([4, 1, 0, 0, 0, 2]), () => client.ws.close(1000));
  await deadline(client.close, 'WS close despite remote reset');
  assert.deepEqual(await deadline(local.waitForIdle(), 'bounded TCP reset'), { orderlyTcp: false });
  assert.equal(reset, true);
});

test('missing upstream FIN fails voluntary drain and blocks reconnect until the deadline', async t => {
  const peer = await backend(t, undefined, true);
  const local = await relay(t, peer);
  const client = await openStream(t, local);
  const backendReadEnded = once(peer.arrivals[0], 'end');
  // With allowHalfOpen the upstream deliberately never ends its write side.
  const drain = local.waitForIdle();
  const started = performance.now();
  client.ws.send(Buffer.from([4, 1, 0, 0, 0, 2]), () => client.ws.close(1000));
  await deadline(Promise.all([client.close, backendReadEnded]), 'client close and delivered TCP FIN');
  const competing = connect(t, local.url);
  await deadline(competing.close, 'reconnect must be rejected during TCP drain');
  assert.equal(competing.errors.length, 1);
  assert.equal(peer.arrivals.length, 1, 'no new TCP dial while previous drain is pending');
  assert.deepEqual(await deadline(drain, 'missing FIN must hit bounded drain deadline'), { orderlyTcp: false });
  assert.ok(performance.now() - started >= 900, 'must honor the drain window rather than abort immediately');
  const fresh = await openStream(t, local);
  assert.equal(peer.arrivals.length, 2, 'failed drain releases the slot for a later independent attempt');
  fresh.ws.close(1000);
  await deadline(fresh.close, 'fresh client close');
});

test('origin, path, and a second active client are rejected before any extra TCP dial', async t => {
  const peer = await backend(t);
  const local = await relay(t, peer);
  for (const [url, options] of [
    [local.url, { origin: 'http://localhost:32123' }],
    [local.url, { origin: 'null' }],
    [local.url, { origin: 'http://127.0.0.1:32124' }],
    [local.url + '?wrong', {}],
  ]) {
    const rejected = connect(t, url, options);
    await deadline(rejected.close, 'unauthorized handshake close');
    assert.equal(rejected.errors.length, 1);
  }
  assert.equal(peer.arrivals.length, 0);
  const first = await openStream(t, local);
  const second = connect(t, local.url);
  await deadline(second.close, 'second client close');
  assert.equal(second.errors.length, 1);
  assert.equal(peer.arrivals.length, 1);
  const tcpClosed = once(peer.arrivals[0], 'close');
  first.ws.send(Buffer.from([4, 1, 0, 0, 0, 2]));
  await deadline(first.close, 'client close');
  await deadline(tcpClosed, 'TCP teardown');
  const next = await openStream(t, local);
  assert.equal(peer.arrivals.length, 2);
  next.ws.close();
  await deadline(next.close, 'second sequential stream close');
});

test('blocks nonliteral targets, wrong ports and UDP without making a TCP connection', async t => {
  const peer = await backend(t);
  const local = await relay(t, peer);
  for (const packet of [
    connectFrame('127.0.0.1'),
    connectFrame('RADIO-fixture.invalid'),
    connectFrame('radio-fixture.invalid\0'),
    connectFrame('radio-fixture.invalid', 25566),
    connectFrame('radio-fixture.invalid', 25565, 2),
  ]) {
    const client = connect(t, local.url);
    assert.deepEqual(await client.next(), GREETING);
    client.ws.send(packet);
    assert.deepEqual(await client.next(), Buffer.from([4, 1, 0, 0, 0, 0x48]));
    assert.equal((await deadline(client.close, 'blocked destination close'))[0], 1008);
  }
  assert.equal(peer.arrivals.length, 0);
});

test('rejects premature data, an extra stream, and oversized frames without forwarding them', async t => {
  const seen = [];
  const peer = await backend(t, (_socket, chunk) => seen.push(chunk));
  const local = await relay(t, peer);
  const premature = connect(t, local.url);
  assert.deepEqual(await premature.next(), GREETING);
  premature.ws.send(dataFrame('no grant'));
  assert.equal((await deadline(premature.close, 'premature data close'))[0], 1002);
  assert.equal(peer.arrivals.length, 0);

  const active = await openStream(t, local);
  active.ws.send(connectFrame('radio-fixture.invalid', 25565, 1, 2));
  assert.equal((await deadline(active.close, 'multiplexed stream close'))[0], 1002);
  assert.equal(peer.arrivals.length, 1);

  const oversized = await openStream(t, local);
  oversized.ws.send(dataFrame(Buffer.alloc(MAX_WISP_DATA_BYTES + 1)));
  await deadline(oversized.close, 'oversized message close');
  assert.equal(peer.arrivals.length, 2);
  assert.deepEqual(seen, []);
});

test('idle and absolute deadlines close TCP and relay shutdown terminates active clients', async t => {
  const peer = await backend(t);
  const idleRelay = await relay(t, peer, { idleMs: 200, maxSessionMs: 1500 });
  const idle = await openStream(t, idleRelay);
  const tcpClosed = once(peer.arrivals[0], 'close');
  assert.deepEqual(await idle.next(), Buffer.from([4, 1, 0, 0, 0, 0x47]));
  assert.equal((await deadline(idle.close, 'idle socket close'))[0], 1008);
  await deadline(tcpClosed, 'idle TCP teardown');

  const totalRelay = await relay(t, peer, { idleMs: 1500, maxSessionMs: 250 });
  const total = await openStream(t, totalRelay);
  assert.deepEqual(await total.next(), Buffer.from([4, 1, 0, 0, 0, 0x47]));
  await deadline(total.close, 'absolute deadline close');
  const controlled = await relay(t, peer);
  const active = await openStream(t, controlled);
  await deadline(controlled.close(), 'explicit relay shutdown');
  await deadline(active.close, 'explicit client shutdown');
});

test('one advertised credit cannot pipeline a second write in the same read', async t => {
  const seen = [];
  const peer = await backend(t, (_socket, chunk) => seen.push(Buffer.from(chunk)));
  const local = await relay(t, peer);
  let socket;
  const client = connect(t, local.url, {
    createConnection() {
      socket = createConnection({ host: HOST, port: Number(new URL(local.url).port) });
      return socket;
    },
  });
  assert.deepEqual(await client.next(), GREETING);
  client.ws.send(connectFrame());
  assert.deepEqual(await client.next(), GRANT);
  // Both WS frames are emitted from one socket write. The relay cannot have
  // completed the first backend write before receiving this second frame.
  socket.cork();
  client.ws.send(dataFrame('first'));
  client.ws.send(dataFrame('forbidden'));
  socket.uncork();
  assert.deepEqual(await client.next(packet => packet[0] === 4), Buffer.from([4, 1, 0, 0, 0, 0x49]));
  assert.equal((await deadline(client.close, 'credit violation close'))[0], 1002);
  assert.ok(Buffer.from('first').subarray(0, Buffer.concat(seen).length).equals(Buffer.concat(seen)));
});
