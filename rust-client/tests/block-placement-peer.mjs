// Synthetic no-auth direct EaglerX v5 / Java 26.2 (776) placement peer.
// Reuses the raw terrain fixture; no assets, account, or third-party server.
// Wire fields checked against mc26-data v0.262.2 packets.json and packet_schema.json.
import assert from 'node:assert/strict';
import { pathToFileURL } from 'node:url';
import { createDirectInteractivePeer, directInteractiveUsername } from './direct-interactive-peer.mjs';
import { terrainSpawn, terrainYaw } from './network-terrain-peer.mjs';

export const blockPlacementUsername = directInteractiveUsername;
export const blockPlacementPath = '/block-placement';
export const blockPlacementFixture = Object.freeze({
  spawn: Object.freeze([...terrainSpawn]),
  yaw: terrainYaw,
  wall: Object.freeze([8, 2, 7]),
  placed: Object.freeze([8, 2, 8]),
  rejected: Object.freeze([8, 2, 9]),
  face: 3, // South, toward the player's eye.
  cursor: Object.freeze([0, 0.62, 1]),
  heldItemId: 1,
  placedStateId: 1,
  initialHeldCount: 2,
});

const fixture = blockPlacementFixture;

function packedBlock([x, y, z]) {
  const body = Buffer.alloc(8);
  body.writeBigUInt64BE(
    ((BigInt(x) & 0x3ffffffn) << 38n) |
    ((BigInt(z) & 0x3ffffffn) << 12n) |
    (BigInt(y) & 0xfffn),
  );
  return body;
}

function initialInventory() {
  const slots = Array.from({ length: 46 }, (_, i) =>
    i === 36 ? Buffer.from([fixture.initialHeldCount, fixture.heldItemId, 0, 0]) : Buffer.from([0]));
  return Buffer.concat([Buffer.from([0x12, 0, 1, slots.length]), ...slots, Buffer.from([0])]);
}

export function createBlockPlacementPeer({ send }) {
  const placements = [];
  let swings = 0;
  let offered = false;
  let pending = null;
  let heldCount = fixture.initialHeldCount;
  let revision = 1;
  let accepted = false;
  let acknowledged = 0;
  const peer = createDirectInteractivePeer({
    send,
    onPlayMessage(message) {
      if (message[0] === 0x42) {
        assert.ok(offered && heldCount > 0, 'offer an authoritative held item before placement');
        assert.ok(!pending && placements.length < 2, 'duplicate or unexpected fixture placement');
        const target = accepted ? fixture.placed : fixture.wall;
        const destination = accepted ? fixture.rejected : fixture.placed;
        const sequence = placements.length + 1;
        assert.equal(message.length, 26, 'Use Item On must be one unframed direct WebSocket message');
        assert.equal(message[1], 0, 'main hand');
        assert.deepEqual(message.subarray(2, 10), packedBlock(target), 'exact clicked block');
        assert.equal(message[10], fixture.face, 'hit the south face of the wall');
        const cursor = [11, 15, 19].map(offset => message.readFloatBE(offset));
        assert.ok(cursor.every((value, index) => Number.isFinite(value) && value >= 0 && value <= 1 &&
          Math.abs(value - fixture.cursor[index]) < 0.015), 'expected normalized wall hit coordinates');
        assert.deepEqual(message.subarray(23), Buffer.from([0, 0, sequence]),
          'outside both block and border with one consecutive sequence');
        pending = { target: [...target], destination: [...destination], cursor, sequence, swing: false };
        placements.push(pending);
        return true;
      }
      if (message[0] === 0x3f) {
        assert.ok(pending && !pending.swing, 'each placement has one following swing');
        assert.deepEqual(message, Buffer.from([0x3f, 0]), 'one main-hand swing message');
        pending.swing = true;
        ++swings;
        return true;
      }
      return false;
    },
  });

  function ack(sequence) {
    peer.sendPlay(Buffer.from([0x04, sequence]));
    acknowledged = sequence;
    pending = null;
  }

  return Object.defineProperties(Object.assign(peer, {
    offerHeldItem() {
      assert.ok(peer.complete && peer.chunkAcks >= 1 && !offered,
        'offer the held item once after terrain is acknowledged');
      peer.sendPlay(initialInventory());
      offered = true;
    },
    acceptPlacement() {
      assert.ok(pending?.swing && pending.sequence === 1 && !accepted,
        'accept only the first complete fixture placement');
      // Ordered authority only: new block, reduced held stack, and interaction ACK.
      peer.sendPlay(Buffer.concat([
        Buffer.from([0x08]), packedBlock(pending.destination), Buffer.from([fixture.placedStateId]),
      ]));
      --heldCount;
      ++revision;
      peer.sendPlay(Buffer.from([0x14, 0, revision, 0, 36, heldCount, fixture.heldItemId, 0, 0]));
      accepted = true;
      ack(pending.sequence);
    },
    rejectPlacement() {
      assert.ok(pending?.swing, 'reject only a complete fixture placement');
      // No terrain or inventory packet on rejection.
      ack(pending.sequence);
    },
  }), {
    placements: {
      enumerable: true,
      get: () => placements.map(entry => ({
        ...entry, target: [...entry.target], destination: [...entry.destination], cursor: [...entry.cursor],
      })),
    },
    swings: { enumerable: true, get: () => swings },
    pendingPlacement: { enumerable: true, get: () => pending?.sequence ?? null },
    authority: {
      enumerable: true,
      get: () => offered ? { heldCount, revision, placed: accepted ? [...fixture.placed] : null, acknowledged } : null,
    },
  });
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { test } = await import('node:test');
  const hex = value => Buffer.from(value.replaceAll(' ', ''), 'hex');
  const opening = [
    '0102000100050001030805526164696f04746573740005526164696f', '0405526164696f000000000000', '08',
    '0005656e5f75730800017f01000000', '0700', '0580000025', '03', '00ac02',
    '1f40200000000000003ff00000000000004028000000000000433400000000000000',
  ].map(hex);
  const first = hex('42 00 0000020000007002 03 00000000 3f1eb852 3f800000 00 00 01');
  const second = hex('42 00 0000020000008002 03 00000000 3f1eb852 3f800000 00 00 02');
  const swing = hex('3f 00');

  function start() {
    const sent = [];
    const peer = createBlockPlacementPeer({ send: body => sent.push(body) });
    for (const body of opening) peer.receive(body, true);
    const chunk = sent.at(-3);
    peer.receive(hex('0b 40800000'), true);
    const heartbeat = sent.at(-1);
    assert.equal(heartbeat[0], 0x2c);
    peer.receive(Buffer.concat([hex('1c'), heartbeat.subarray(1)]), true);
    return { peer, sent, chunk };
  }

  test('the wire terrain contains stone at the aimed cell and resident air in both adjacent cells', () => {
    const { chunk } = start();
    assert.equal(chunk[0], 0x2d);
    const storage = chunk.length - 7 - 2 - 2048;
    const palette = [...chunk.subarray(storage - 3, storage)];
    assert.deepEqual(palette, [0, 9, 1]);
    const get = ([x, y, z]) => {
      const word = chunk.readBigUInt64BE(storage + (y * 16 + z) * 8);
      return palette[Number((word >> BigInt(x * 4)) & 15n)];
    };
    assert.equal(get(fixture.wall), fixture.placedStateId);
    assert.equal(get(fixture.placed), 0);
    assert.equal(get(fixture.rejected), 0);
    assert.ok(fixture.spawn[2] - 0.3 > fixture.rejected[2] + 1);
  });

  test('one raw placement and swing stay pending until explicit server update, correction and ACK', () => {
    const { peer, sent } = start();
    assert.throws(() => peer.receive(first, true), /authoritative held item/);
    peer.offerHeldItem();
    const inventory = sent.at(-1);
    assert.deepEqual(inventory.subarray(0, 4), hex('12 00 01 2e'));
    assert.deepEqual(inventory.subarray(4, 40), Buffer.alloc(36));
    assert.deepEqual(inventory.subarray(40, 44), hex('02 01 00 00'));
    assert.deepEqual(inventory.subarray(44), Buffer.alloc(10));
    const before = sent.length;
    peer.receive(first, true);
    assert.equal(peer.pendingPlacement, 1);
    assert.equal(peer.placements.length, 1);
    assert.deepEqual(peer.placements[0].target, fixture.wall);
    assert.deepEqual(peer.placements[0].destination, fixture.placed);
    assert.throws(() => peer.receive(first, true), /duplicate or unexpected/);
    assert.throws(() => peer.acceptPlacement(), /complete fixture placement/);
    peer.receive(swing, true);
    assert.throws(() => peer.receive(swing, true), /one following swing/);
    assert.equal(sent.length, before, 'receipt must not speculate or ACK');
    assert.deepEqual(peer.authority, { heldCount: 2, revision: 1, placed: null, acknowledged: 0 });

    peer.acceptPlacement();
    assert.deepEqual(sent.slice(-3), [
      hex('08 0000020000008002 01'), hex('14 00 02 00 24 01 01 00 00'), hex('04 01'),
    ]);
    assert.equal(peer.pendingPlacement, null);
    assert.deepEqual(peer.authority, { heldCount: 1, revision: 2, placed: [8, 2, 8], acknowledged: 1 });

    peer.receive(second, true);
    peer.receive(swing, true);
    assert.equal(peer.swings, 2);
    assert.deepEqual(peer.placements[1].destination, fixture.rejected);
    const beforeReject = sent.length;
    peer.rejectPlacement();
    assert.deepEqual(sent.slice(beforeReject), [hex('04 02')]);
    assert.deepEqual(peer.authority, { heldCount: 1, revision: 2, placed: [8, 2, 8], acknowledged: 2 });
    peer.observeClose(1000);
  });

  test('wrong hit fields and coalesced or repeated messages do not establish authority', () => {
    const { peer } = start();
    peer.offerHeldItem();
    assert.throws(() => peer.receive(Buffer.concat([first, swing]), true), /one unframed/);
    assert.throws(() => peer.receive(second, true), /exact clicked block/);
    const wrongSequence = Buffer.from(first);
    wrongSequence[25] = 2;
    assert.throws(() => peer.receive(wrongSequence, true), /consecutive sequence/);
    const wrongHit = Buffer.from(first);
    wrongHit.writeFloatBE(NaN, 19);
    assert.throws(() => peer.receive(wrongHit, true), /normalized wall hit/);
    assert.throws(() => peer.receive(swing, true), /one following swing/);
    assert.equal(peer.pendingPlacement, null);
    assert.equal(peer.placements.length, 0);
    assert.equal(peer.authority.placed, null);
  });
}
