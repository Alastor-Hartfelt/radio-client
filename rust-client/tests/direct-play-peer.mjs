// Independent synthetic no-auth EaglerX v5/776 Play peer.
// The caller supplies a loopback-only WebSocket and calls receive once per message.
// This deliberately never assembles a TCP stream or accepts public connections.
import assert from 'node:assert/strict';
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

const hello = hex('01 02 00 01 00 05 00 01 03 08 05 52 61 64 69 6f 04 74 65 73 74 00 00');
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
