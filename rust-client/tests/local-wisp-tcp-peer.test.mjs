import assert from 'node:assert/strict';
import { once } from 'node:events';
import { createConnection } from 'node:net';
import { test } from 'node:test';
import { setTimeout as delay } from 'node:timers/promises';
import { deflateSync, inflateSync } from 'node:zlib';
import { WebSocket } from 'ws';
import { expectedTrace } from './login-relay-peer.mjs';
import { startLocalWispRelay } from './local-wisp-relay.mjs';
import { startLocalWispTcpPeer } from './local-wisp-tcp-peer.mjs';
import { fixtureChunk, terrainSpawn, terrainYaw } from './network-terrain-peer.mjs';

const HOST = '127.0.0.1';
const VIRTUAL_HOST = 'radio-fixture.invalid';
const ORIGIN_PORT = 32129;
const THRESHOLD = 8;
// One built-in Website link, a reserved .invalid address that must remain inert.
const LINK_BODY = Buffer.concat([
  Buffer.from([1, 1, 6, 21]), Buffer.from('https://radio.invalid'),
]);
const PROFILE_ID = Buffer.alloc(16, 0x69);
const LOGIN = Buffer.concat([
  Buffer.from([0, 12]), Buffer.from('RadioFixture'), PROFILE_ID,
]);
const HANDSHAKE = Buffer.concat([
  Buffer.from([0, 0x88, 0x06, 21]),
  Buffer.from(VIRTUAL_HOST),
  Buffer.from([0x63, 0xdd, 2]), // Java port is big-endian.
]);
const CONNECT = Buffer.concat([
  Buffer.from([1, 1, 0, 0, 0, 1, 0xdd, 0x63]), // Wisp port is little-endian.
  Buffer.from(VIRTUAL_HOST),
]);
const GREETING = Buffer.from([3, 0, 0, 0, 0, 0, 0, 0, 0]);
const GRANT = Buffer.from([3, 1, 0, 0, 0, 1, 0, 0, 0]);

function varint(value) {
  const bytes = [];
  do {
    const low = value & 127;
    value >>>= 7;
    bytes.push(low | (value ? 128 : 0));
  } while (value);
  return Buffer.from(bytes);
}

function readVarint(bytes) {
  let value = 0;
  for (let i = 0; i < 3; i++) {
    if (i >= bytes.length) return null;
    value |= (bytes[i] & 127) << (i * 7);
    if ((bytes[i] & 128) === 0) return [value, i + 1];
  }
  assert.fail('invalid server VarInt');
}

function wrap(body, compressed = true) {
  const payload = !compressed ? body : body.length < THRESHOLD
    ? Buffer.concat([Buffer.from([0]), body])
    : Buffer.concat([varint(body.length), deflateSync(body)]);
  return Buffer.concat([varint(payload.length), payload]);
}

async function timed(promise, label) {
  let timer;
  try {
    return await Promise.race([promise, new Promise((_, reject) => {
      timer = setTimeout(() => reject(new Error(label)), 2500);
    })]);
  } finally {
    clearTimeout(timer);
  }
}

async function waitFor(poll) {
  const end = Date.now() + 2000;
  while (Date.now() < end) {
    const result = poll();
    if (result !== undefined) return result;
    await delay(2);
  }
  throw new Error('timed out reading synthetic protocol data');
}

function openWispClient(t, url) {
  const ws = new WebSocket(url, { origin: `http://${HOST}:${ORIGIN_PORT}` });
  t.after(() => ws.terminate());
  const errors = [];
  const control = [];
  let pending = Buffer.alloc(0);
  ws.on('error', error => errors.push(error));
  ws.on('message', (bytes, binary) => {
    assert.ok(binary);
    if (bytes[0] === 2) {
      assert.equal(bytes.readUInt32LE(1), 1);
      pending = Buffer.concat([pending, bytes.subarray(5)]);
    } else {
      control.push(bytes);
    }
  });
  const close = once(ws, 'close');

  return {
    ws, errors, close,
    nextControl: () => waitFor(() => control.shift()),
    async write(bytes) {
      assert.deepEqual(await waitFor(() => control.shift()), GRANT);
      ws.send(Buffer.concat([Buffer.from([2, 1, 0, 0, 0]), bytes]));
    },
    nextPacket(compressed = true) {
      return waitFor(() => {
        const outer = readVarint(pending);
        if (!outer) return undefined;
        const [length, width] = outer;
        if (pending.length < length + width) return undefined;
        const frame = pending.subarray(width, width + length);
        pending = pending.subarray(width + length);
        if (!compressed) return frame;
        const [expanded, prefix] = readVarint(frame);
        if (expanded === 0) return frame.subarray(prefix);
        const data = inflateSync(frame.subarray(prefix), { maxOutputLength: expanded });
        assert.equal(data.length, expanded);
        return data;
      });
    },
  };
}

test('actual local Wisp adapter carries protocol-776 TCP through first Play terrain', async t => {
  const backend = await startLocalWispTcpPeer();
  t.after(() => backend.close());
  const relay = await startLocalWispRelay({ backendPort: backend.port, originPort: ORIGIN_PORT });
  t.after(() => relay.close());
  const client = openWispClient(t, relay.url);
  assert.deepEqual(await client.nextControl(), GREETING);
  client.ws.send(CONNECT);

  // deliberately split the first frame, then coalesce the rest and Login Start.
  const framedHandshake = wrap(HANDSHAKE, false);
  await client.write(framedHandshake.subarray(0, 1));
  await client.write(Buffer.concat([framedHandshake.subarray(1), wrap(LOGIN, false)]));
  assert.deepEqual(await client.nextPacket(false), Buffer.from([3, THRESHOLD]));
  const login = await client.nextPacket();
  assert.equal(login[0], 2);
  assert.deepEqual(login.subarray(1, 17), PROFILE_ID);
  await client.write(Buffer.concat([
    wrap(Buffer.from([3])),
    wrap(Buffer.from('0005656e5f75730800017f01000000', 'hex')),
  ]));

  assert.equal((await client.nextPacket())[0], 0x0e); // known packs, must not falsely claim cached data
  const keepAlive = await client.nextPacket();
  const ping = await client.nextPacket();
  assert.equal(keepAlive[0], 4);
  assert.equal(ping[0], 5);
  await client.write(Buffer.concat([wrap(Buffer.from([7, 0])), wrap(keepAlive), wrap(ping)]));
  for (const id of [7, 7, 0x0c]) {
    assert.equal((await client.nextPacket())[0], id);
  }
  assert.deepEqual(await client.nextPacket(), Buffer.concat([Buffer.from([0x10]), LINK_BODY]));
  assert.deepEqual(await client.nextPacket(), Buffer.from([3]));
  await client.write(wrap(Buffer.from([3])));

  assert.equal((await client.nextPacket())[0], 0x31);
  assert.deepEqual(await client.nextPacket(), Buffer.concat([Buffer.from([0x89, 1]), LINK_BODY]));
  const spawn = await client.nextPacket();
  assert.deepEqual(spawn.subarray(0, 3), Buffer.from([0x48, 0xac, 2]));
  const echo = Buffer.alloc(34);
  echo[0] = 0x1f;
  terrainSpawn.forEach((value, axis) => echo.writeDoubleBE(value, 1 + axis * 8));
  echo.writeFloatBE(terrainYaw, 25);
  await client.write(Buffer.concat([wrap(Buffer.from([0, 0xac, 2])), wrap(echo)]));
  assert.deepEqual(await client.nextPacket(), fixtureChunk());

  client.ws.send(Buffer.from([4, 1, 0, 0, 0, 2]));
  await timed(client.close, 'Wisp did not close');
  assert.deepEqual(client.errors, []);
  assert.equal(backend.connections.length, 1);
  const [tcp] = backend.connections;
  await timed(tcp.closed, 'TCP peer socket did not close');
  assert.deepEqual(tcp.trace, expectedTrace('/compression-mixed', true));
  assert.equal(tcp.complete, true);
  assert.equal(tcp.error, null);
});

test('TCP peer rejects wrong protocol and keeps errors confined to each connection', async t => {
  const peer = await startLocalWispTcpPeer({ mode: 'configuration' });
  t.after(() => peer.close());
  const bad = createConnection({ host: HOST, port: peer.port });
  t.after(() => bad.destroy());
  await once(bad, 'connect');
  const badHandshake = Buffer.from(HANDSHAKE);
  badHandshake[1] = 0x89; // 777, not the pinned 776 protocol.
  const badClose = once(bad, 'close');
  bad.write(wrap(badHandshake, false));
  await timed(badClose, 'wrong protocol connection did not close');
  const [invalid] = peer.connections;
  await timed(invalid.closed, 'wrong-protocol fixture did not settle');
  assert.equal(invalid.complete, false);
  assert.deepEqual(invalid.trace, []);
  assert.match(invalid.error, /invalid protocol-776 fixture input/);

  const incomplete = createConnection({ host: HOST, port: peer.port });
  t.after(() => incomplete.destroy());
  await once(incomplete, 'connect');
  incomplete.end(wrap(HANDSHAKE, false));
  await timed(once(incomplete, 'close'), 'incomplete client did not close');
  const incompleteTrace = peer.connections[1];
  await timed(incompleteTrace.closed, 'incomplete fixture did not settle');
  assert.deepEqual(incompleteTrace.trace, ['handshake-776-login']);
  assert.equal(incompleteTrace.complete, false);
  assert.match(incompleteTrace.error, /closed before exchange completed/);
});
