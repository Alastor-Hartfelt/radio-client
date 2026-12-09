// Synthetic direct v5/776 metadata, checked against pinned mc26-data v0.262.2
// packet_schema.json, packets.json and Mojang's 26.2 wire decoders.
// No command invocation, profile authentication, recipe UI or external endpoint.
import assert from 'node:assert/strict';
import { pathToFileURL } from 'node:url';
import { createDirectPlayPeer, directTerrainUsername } from './direct-play-peer.mjs';

export const playMetadataUsername = directTerrainUsername;
export const playMetadataPath = '/play-metadata';
export const malformedMetadataPath = '/play-metadata-malformed';

const uuid = Array(16).fill(0x5a);
const commands = Buffer.from('10 02 00 01 01 05 00 04 68 65 6c 70 00'.replaceAll(' ', ''), 'hex');
const playerInfo = Buffer.from([0x46, 0x1d, 1, ...uuid, 5, ...Buffer.from('Radio'), 0, 1, 1, 0x96, 1]);
const playerRemove = Buffer.from([0x45, 1, ...uuid]);
const recipes = Buffer.from([0x85, 1, 0, 1, 2, 1, 5, 0xb7, 2, 2, 0, 0]);
// Active speed effect on the synthetic local entity (23), then removal.
const updateEffect = Buffer.from([0x84, 1, 23, 0, 1, 0xd8, 4, 6]);
const removeEffect = Buffer.from([0x4e, 23, 0]);
// Signed head angle and mixed-endian LP_VEC3 for synthetic entity 23.
const turnHead = Buffer.from([0x53, 23, 0xc0]);
const setMotion = Buffer.from([0x65, 23, 0xf1, 0xff, 0x3f, 0xfe, 0xff, 0xff]);
// Ordinary border initialization, then every known border-change wire shape.
const initializeBorder = Buffer.from('2b000000000000000000000000000000004050000000000000405000000000000000f086a70e050f', 'hex');
const borderCenter = Buffer.from('58c0290000000000004035400000000000', 'hex');
const borderLerp = Buffer.from('5940500000000000004048000000000000c413', 'hex');
const borderSize = Buffer.from('5a4048000000000000', 'hex');
const borderWarnDelay = Buffer.from('5b0f', 'hex');
const borderWarnDistance = Buffer.from('5cac02', 'hex');
// Initial tracked vehicle pairing and an explicit empty passenger list.
const pairPassengers = Buffer.from([0x6b, 0xac, 2, 2, 23, 0xad, 2]);
const clearPassengers = Buffer.from([0x6b, 0xac, 2, 0]);
const truncatedCommands = Buffer.from([0x10, 1]); // Declares a node; then abruptly ends.

export function expectedMetadata(path) {
  assert.ok(path === playMetadataPath || path === malformedMetadataPath);
  return (path === playMetadataPath ? [commands, playerInfo, playerRemove, recipes, updateEffect, removeEffect, turnHead, setMotion,
    initializeBorder, borderCenter, borderLerp, borderSize, borderWarnDelay, borderWarnDistance, pairPassengers, clearPassengers] : [truncatedCommands])
    .map(frame => Buffer.from(frame));
}

export function createPlayMetadataPeer({ send, path = playMetadataPath }) {
  return createHeldTerrainPeer({ send, frames: expectedMetadata(path), allowTerrain: path === playMetadataPath });
}

export function createHeldTerrainPeer({ send, frames, allowTerrain }) {
  assert.equal(typeof send, 'function');
  assert.ok(Array.isArray(frames) && frames.length > 0 && frames.length <= 16 &&
    frames.every(frame => Buffer.isBuffer(frame) && frame.length > 0 && frame.length <= 4096));
  frames = frames.map(frame => Buffer.from(frame));
  let terrain;
  let phase = 'joining';
  const events = [];
  const peer = createDirectPlayPeer({
    mode: '/terrain',
    send(body) {
      if (peer.complete && body[0] === 0x2d) {
        assert.equal(phase, 'joining');
        terrain = body;
        phase = 'holding-terrain';
      } else {
        send(body);
      }
    },
  });
  return Object.defineProperties(Object.assign(peer, {
    sendMetadata() {
      assert.equal(phase, 'holding-terrain');
      phase = 'metadata-sent';
      for (const frame of frames) {
        events.push(frame[0] === 0x85 ? 0x85 : frame.readUInt8(0));
        send(Buffer.from(frame));
      }
    },
    releaseTerrain() {
      assert.equal(phase, 'metadata-sent');
      assert.equal(allowTerrain, true, 'malformed metadata fixture never releases the first column');
      const body = terrain;
      terrain = undefined;
      phase = 'terrain-sent';
      events.push(0x2d);
      send(body);
    },
  }), {
    metadataPhase: { enumerable: true, get: () => phase },
    metadataEvents: { enumerable: true, get: () => events.slice() },
  });
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { test } = await import('node:test');
  const join = [
    '0102000100050001030805526164696f04746573740005526164696f', '0405526164696f000000000000', '08',
    '0005656e5f75730800017f01000000', '0700', '0580000025', '03', '00ac02',
    '1f40200000000000003ff00000000000004028000000000000433400000000000000',
  ].map(hex => Buffer.from(hex, 'hex'));
  test('all receipt-only metadata follows verified spawn and precedes the only terrain body', () => {
    const sent = [];
    const peer = createPlayMetadataPeer({ send: body => sent.push(body) });
    assert.throws(() => peer.sendMetadata(), /holding-terrain/);
    for (const packet of join) peer.receive(packet, true);
    const before = sent.length;
    assert.equal(peer.metadataPhase, 'holding-terrain');
    assert.equal(sent.at(-1)[0], 0x48, 'no initial terrain already escaped');
    peer.sendMetadata();
    assert.deepEqual(sent.slice(before), expectedMetadata(playMetadataPath));
    peer.releaseTerrain();
    assert.deepEqual(peer.metadataEvents, [0x10, 0x46, 0x45, 0x85, 0x84, 0x4e, 0x53, 0x65, 0x2b, 0x58, 0x59, 0x5a, 0x5b, 0x5c, 0x6b, 0x6b, 0x2d]);
    assert.equal(sent.at(-1)[0], 0x2d);
    assert.throws(() => peer.receive(Buffer.from([0x06]), true), /unexpected extra/);
  });
  test('malformed known packet does not release an initial column', () => {
    const sent = [];
    const peer = createPlayMetadataPeer({ send: body => sent.push(body), path: malformedMetadataPath });
    for (const packet of join) peer.receive(packet, true);
    peer.sendMetadata();
    assert.deepEqual(sent.at(-1), Buffer.from([0x10, 1]));
    assert.throws(() => peer.releaseTerrain(), /never releases/);
    assert.deepEqual(peer.metadataEvents, [0x10]);
  });
}
