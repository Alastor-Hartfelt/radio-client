// Synthetic local EaglerX / Java 26.2 observation peer. No attacks, server
// authentication, health semantics or gameplay are implied. The browser runs
// the actual client and this peer only emits literal protocol-776 notices.
import assert from 'node:assert/strict';
import { pathToFileURL } from 'node:url';
import { createDirectInteractivePeer, directInteractiveUsername } from './direct-interactive-peer.mjs';

export const hurtFixturePath = '/entity-hurt';
export const hurtFixtureUsername = directInteractiveUsername;
const target = 42, other = 43, pig = 100;
const vectors = Object.freeze({
  target: '2a 2a c2 b4 00 00',   // Known rendered remote actor; -90 yaw.
  local: '2a 17 42 b4 00 00',    // Login local player is 23; +90 yaw.
  unknown: '2a 63 00 00 00 00', // Actor 99 was never spawned.
  damage: '19 2a 00 00 00 00',  // Victim 42, type 0, no cause/direct/position.
  unrelated: '35 2b 00 00 00 00 00 00 01', // Zero-delta motion for pig 43, not HurtAnimation.
  remove: '4d 01 2a',
});
const hex = value => Buffer.from(value.replaceAll(' ', ''), 'hex');

function pigSpawn(id, x, uuidByte) {
  const position = Buffer.alloc(24);
  [x, 1, 10.25].forEach((value, axis) => position.writeDoubleBE(value, axis * 8));
  return Buffer.concat([
    Buffer.from([0x01, id]), Buffer.alloc(16, uuidByte), Buffer.from([pig]), position,
    Buffer.alloc(5), // Zero velocity marker, pitch, yaw, head yaw and data.
  ]);
}

export function createDirectHurtPeer({ send }) {
  const peer = createDirectInteractivePeer({ send });
  const emit = (label, bytes) => {
    assert.ok(peer.complete && peer.chunkAcks >= 1 && !peer.closed, 'requires active Play and terrain');
    peer.sendPlay(bytes);
    events.push(label);
  };
  const events = [];
  let state = 'ready';
  return Object.assign(peer, {
    pose() {
      return peer.sendTeleport({ position: [8, 1, 12], yaw: 180, pitch: 27 });
    },
    spawnPair() {
      assert.equal(state, 'ready');
      emit('spawn-target', pigSpawn(target, 7.25, 0x44));
      emit('spawn-other', pigSpawn(other, 8.75, 0x55));
      state = 'spawned';
    },
    notice(kind) {
      assert.equal(state, 'spawned');
      assert.ok(['target', 'local', 'unknown', 'damage', 'unrelated'].includes(kind));
      emit(kind, hex(vectors[kind]));
    },
    removeTarget() {
      assert.equal(state, 'spawned');
      emit('remove-target', hex(vectors.remove));
      state = 'removed';
    },
    respawnTarget() {
      assert.equal(state, 'removed');
      // Reuse the same numeric ID, but never reuse the previous UUID/lifetime.
      emit('respawn-target', pigSpawn(target, 7.25, 0x66));
      state = 'spawned';
    },
    observationTrace() { return events.slice(); },
  });
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { test } = await import('node:test');
  test('pinned HurtAnimation and ignored notice vectors; same numeric ID, fresh UUID', () => {
    const sent = [];
    const peer = createDirectHurtPeer({ send: bytes => sent.push(bytes) });
    const initial = [
      '0102000100050001030805526164696f04746573740005526164696f',
      '0405526164696f000000000000', '08', '0005656e5f75730800017f01000000', '0700',
      '0580000025', '03', '00ac02',
      '1f40200000000000003ff00000000000004028000000000000433400000000000000',
    ];
    assert.throws(() => peer.spawnPair(), /requires active/);
    initial.forEach(bytes => peer.receive(hex(bytes), true));
    peer.receive(hex('0b 40800000'), true);
    peer.receive(Buffer.concat([hex('1c'), sent.at(-1).subarray(1)]), true);
    const start = sent.length;
    peer.spawnPair();
    for (const kind of ['unrelated', 'local', 'unknown', 'damage', 'target']) peer.notice(kind);
    peer.removeTarget();
    peer.respawnTarget();
    const [first, secondary, unrelated, local, unknown, damage, hurt, removal, second] = sent.slice(start);
    assert.equal(first.length, 48);
    assert.deepEqual(first.subarray(0, 2), hex('01 2a'));
    assert.deepEqual(secondary.subarray(0, 2), hex('01 2b'));
    assert.deepEqual(unrelated, hex('35 2b 0000 0000 0000 01'));
    assert.deepEqual(local, hex('2a 17 42b40000'));
    assert.deepEqual(unknown, hex('2a 63 00000000'));
    assert.deepEqual(damage, hex('19 2a 00000000'));
    assert.deepEqual(hurt, hex('2a 2a c2b40000'));
    assert.deepEqual(removal, hex('4d 01 2a'));
    assert.deepEqual(second.subarray(0, 2), first.subarray(0, 2));
    assert.deepEqual(second.subarray(18), first.subarray(18));
    assert.notDeepEqual(second.subarray(2, 18), first.subarray(2, 18));
    assert.throws(() => peer.receive(hurt, true), /unexpected direct Play message/);
    peer.observeClose(1000);
  });
}
