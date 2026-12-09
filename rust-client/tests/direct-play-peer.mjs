// Independent synthetic no-auth EaglerX v5/776 Play peer.
// The caller supplies a loopback-only WebSocket and calls receive once per message.
// This deliberately never assembles a TCP stream or accepts public connections.
import assert from 'node:assert/strict';
import { pathToFileURL } from 'node:url';
import { fixtureChunk, fixtureRegistries, terrainSpawn, terrainYaw } from './network-terrain-peer.mjs';

const hex = value => Buffer.from(value.replaceAll(' ', ''), 'hex');
const cap = 4096;
export const directTerrainUsername = 'Radio';
export const directPlayModes = Object.freeze(['/terrain', '/terrain-tcp-framed', '/terrain-coalesced']);

function varint(value) {
  const bytes = [];
  do {
    bytes.push((value & 127) | (value > 127 ? 128 : 0));
    value >>>= 7;
  } while (value);
  return Buffer.from(bytes);
}

function string(value) {
  return Buffer.concat([varint(Buffer.byteLength(value)), Buffer.from(value)]);
}

// Brand and build remain unchanged. The auth option is explicitly zero,
// followed by the same canonical length-prefixed username as RequestLogin.
const hello = hex('01 02 00 01 00 05 00 01 03 08 05 52 61 64 69 6f 04 74 65 73 74 00 05 52 61 64 69 6f');
const offer = hex('02 00 05 03 08 07 46 69 78 74 75 72 65 04 74 65 73 74 00 00 00 00');
const login = hex('04 05 52 61 64 69 6f 00 00 00 00 00 00');
const allow = hex('05 05 52 61 64 69 6f 01 23 45 67 89 ab cd ef fe dc ba 98 76 54 32 10 00 00');
const clientInfo = hex('00 05 65 6e 5f 75 73 08 00 01 7f 01 00 00 00');
const knownPacks = Buffer.concat([Buffer.from([0x0e, 1]), string('minecraft'), string('core'), string('26.2')]);
const enabled = Buffer.concat([Buffer.from([0x0c, 1]), string('minecraft:vanilla')]);
const ping = hex('05 80 00 00 25');
const finish = hex('03');

function playLogin() {
  const level = string('minecraft:overworld');
  return Buffer.concat([
    hex('31 00 00 00 17 00 01'), level,
    hex('14 08 06 00 01 00 00'), level,
    hex('00 00 00 00 00 00 00 2a 01 ff 00 01 00 00 3f 00 00'),
  ]);
}

function position() {
  // Teleport ID 300 (ac 02), positive absolute spawn, zero delta/relative flags.
  const body = Buffer.alloc(63);
  body.set(hex('48 ac 02'));
  terrainSpawn.forEach((value, axis) => body.writeDoubleBE(value, 3 + axis * 8));
  body.writeFloatBE(terrainYaw, 51);
  return body;
}

function expectedPositionEcho() {
  const body = Buffer.alloc(34);
  body[0] = 0x1f;
  terrainSpawn.forEach((value, axis) => body.writeDoubleBE(value, 1 + axis * 8));
  body.writeFloatBE(terrainYaw, 25);
  return body;
}

const configurationTrace = Object.freeze([
  'hello-v5-776', 'login-request', 'finish-eagler-login', 'client-info',
  'empty-known-packs', 'pong', 'configuration-finish-ack',
]);

export function expectedDirectPlayTrace(mode = '/terrain') {
  assert.ok(directPlayModes.includes(mode), 'unknown direct Play fixture mode');
  return mode === '/terrain-coalesced'
    ? [...configurationTrace]
    : [...configurationTrace, 'play-teleport-ack', 'play-spawn-position'];
}

export function createDirectPlayPeer({ send, mode = '/terrain' }) {
  assert.ok(directPlayModes.includes(mode), 'unknown direct Play fixture mode');
  assert.equal(typeof send, 'function');
  const trace = [];
  const names = expectedDirectPlayTrace(mode);
  const steps = [
    [hello, () => [offer]],
    [login, () => [allow]],
    [hex('08'), () => [hex('09')]],
    [clientInfo, () => [knownPacks, ping]],
    [hex('07 00'), () => []],
    [ping, () => [...fixtureRegistries(), enabled, finish]],
    [finish, () => mode === '/terrain-coalesced'
      ? [Buffer.concat([playLogin(), position()])]
      : [playLogin(), position()]],
    [hex('00 ac 02'), () => []],
    [expectedPositionEcho(), () => {
      const chunk = fixtureChunk();
      return mode === '/terrain-tcp-framed'
        ? [Buffer.concat([varint(chunk.length), chunk])]
        : [chunk];
    }],
  ];

  return {
    trace,
    // Only certifies that this peer consumed every expected client message;
    // the browser test separately verifies acceptance/rejection of sent data.
    get complete() { return trace.length === names.length; },
    receive(bytes, binary) {
      assert.equal(binary, true, 'expected one binary WebSocket message');
      assert.ok(Buffer.isBuffer(bytes) && bytes.length > 0 && bytes.length <= cap, 'invalid direct peer message size');
      const index = trace.length;
      assert.ok(index < names.length, 'unexpected extra direct Play client message');
      const [expected, replies] = steps[index];
      assert.deepEqual(bytes, expected, `${names[index]} must be one unframed WebSocket message`);
      trace.push(names[index]);
      for (const reply of replies()) {
        assert.ok(reply.length > 0 && reply.length <= cap, 'direct fixture generated invalid outbound message size');
        send(Buffer.from(reply));
      }
    },
  };
}

// `node --test tests/direct-play-peer.mjs` exercises the peer in isolation,
// without registering tests when imported by a Chromium fixture runner.
if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { test } = await import('node:test');
  const clientPackets = [
    '0102000100050001030805526164696f04746573740005526164696f',
    '0405526164696f000000000000',
    '08',
    '0005656e5f75730800017f01000000',
    '0700',
    '0580000025',
    '03',
    '00ac02',
    '1f40200000000000003ff00000000000004028000000000000433400000000000000',
  ].map(hex);

  for (const mode of directPlayModes) {
    test(`synthetic direct Play peer: ${mode}`, () => {
      const sent = [];
      const peer = createDirectPlayPeer({ send: packet => sent.push(packet), mode });
      const length = mode === '/terrain-coalesced' ? 7 : 9;
      for (const bytes of clientPackets.slice(0, length)) peer.receive(bytes, true);
      assert.ok(peer.complete);
      assert.deepEqual(peer.trace, expectedDirectPlayTrace(mode));
      assert.deepEqual(sent.slice(0, 9).map(reply => reply[0]), [2, 5, 9, 14, 5, 7, 7, 12, 3]);
      if (mode === '/terrain-coalesced') {
        assert.equal(sent.length, 10);
        assert.equal(sent[9][0], 0x31);
        assert.deepEqual(sent[9].subarray(-63, -60), hex('48 ac 02'));
      } else {
        assert.equal(sent.length, 12);
        assert.equal(sent[9][0], 0x31);
        assert.deepEqual(sent[10].subarray(0, 3), hex('48 ac 02'));
        const chunk = fixtureChunk();
        if (mode === '/terrain') assert.deepEqual(sent[11], chunk);
        else {
          assert.notEqual(sent[11][0], 0x2d);
          assert.deepEqual(sent[11].subarray(2), chunk);
        }
      }
      assert.throws(() => peer.receive(clientPackets[0], true), /unexpected extra/);
    });
  }

  test('synthetic direct peer pins one unauthenticated identity across Hello and RequestLogin', () => {
    const sent = [];
    const peer = createDirectPlayPeer({ send: bytes => sent.push(bytes) });
    const [expectedHello, expectedLogin] = clientPackets;
    const helloPrefix = expectedHello.subarray(0, -6);
    const [auth, len, ...name] = expectedHello.subarray(-7);
    assert.deepEqual([auth, len, Buffer.from(name).toString('ascii')], [0, 5, 'Radio']);
    assert.equal(expectedLogin.subarray(2, 7).toString('ascii'), 'Radio');
    assert.deepEqual(expectedLogin.subarray(7), Buffer.alloc(6));
    const optsAuth = Buffer.from(expectedHello);
    optsAuth[optsAuth.length - 7] = 1;
    for (const invalid of [
      Buffer.concat([helloPrefix, Buffer.from([0])]), // formerly empty identity
      Buffer.concat([helloPrefix, Buffer.from([5]), Buffer.from('Other')]),
      optsAuth,
      Buffer.concat([expectedHello, Buffer.from([0])]),
    ]) assert.throws(() => peer.receive(invalid, true), /hello-v5-776 must be one unframed/);
    assert.deepEqual(sent, []);
    peer.receive(expectedHello, true);
    assert.deepEqual(sent, [offer]);
    const changedName = Buffer.from(expectedLogin);
    changedName.set(Buffer.from('Other'), 2);
    assert.throws(() => peer.receive(changedName, true), /login-request must be one unframed/);
    for (let index = 7; index < expectedLogin.length; index++) {
      const extra = Buffer.from(expectedLogin);
      extra[index] = 1;
      assert.throws(() => peer.receive(extra, true), /login-request must be one unframed/);
    }
    assert.deepEqual(sent, [offer]);
    peer.receive(expectedLogin, true);
    assert.deepEqual(sent, [offer, allow]);
  });

  test('synthetic direct Play peer rejects text, split, empty, oversize and coalesced client messages', () => {
    const expected = clientPackets[0];
    const peer = createDirectPlayPeer({ send: () => {} });
    assert.throws(() => peer.receive(expected, false), /one binary/);
    assert.throws(() => peer.receive(expected.subarray(0, 5), true), /one unframed/);
    assert.throws(() => peer.receive(Buffer.alloc(0), true), /message size/);
    assert.throws(() => peer.receive(Buffer.alloc(4097), true), /message size/);
    assert.throws(() => peer.receive(Buffer.concat([expected, clientPackets[1]]), true), /one unframed/);
    assert.deepEqual(peer.trace, []);
  });
}
