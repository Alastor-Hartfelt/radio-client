// Synthetic no-auth direct 26.2 (776) player menu 0. The caller supplies an
// isolated loopback socket; there is no account, external server or inventory UI.
// Wire layout: mc26-data v0.262.2 packets.json and packet_schema.json.
import assert from 'node:assert/strict';
import { pathToFileURL } from 'node:url';
import { createDirectInteractivePeer, directInteractiveUsername } from './direct-interactive-peer.mjs';

export const menuSwapUsername = directInteractiveUsername;
export const menuSwapFixture = Object.freeze({
  source: 9,
  button: 0,
  destination: 36,
  initial: Object.freeze({ itemId: 1, count: 2 }),
  held: Object.freeze({ itemId: 9, count: 3 }),
});
const { source, button, destination, initial, held } = menuSwapFixture;
const menuSize = 46;
const partialSlot = 10;
const partialItem = { itemId: 1, count: 5 };

function varint(value) {
  const bytes = [];
  do {
    bytes.push((value & 127) | (value > 127 ? 128 : 0));
    value >>>= 7;
  } while (value);
  return Buffer.from(bytes);
}

function indexField(value) {
  const bytes = Buffer.alloc(2);
  bytes.writeInt16BE(value);
  return bytes;
}

function fullStack(stack) {
  return stack
    ? Buffer.concat([varint(stack.count), varint(stack.itemId), Buffer.from([0, 0])])
    : Buffer.from([0]);
}

function hashedStack(stack) {
  // Optional present flag, registered item ID, count and empty component hash sets.
  return Buffer.concat([Buffer.from([1]), varint(stack.itemId), varint(stack.count), Buffer.from([0, 0])]);
}

function snapshot(revision, storage, hotbar, corrected) {
  const slots = Array.from({ length: menuSize }, (_, i) =>
    fullStack(i === source ? storage : i === destination ? hotbar : i === partialSlot && corrected ? partialItem : null));
  return Buffer.concat([Buffer.from([0x12, 0]), varint(revision), varint(menuSize), ...slots, Buffer.from([0])]);
}

function click(revision, storage, hotbar) {
  return Buffer.concat([
    Buffer.from([0x12, 0]), varint(revision), indexField(source), Buffer.from([button, 2, 2]),
    indexField(source), hashedStack(hotbar),
    indexField(destination), hashedStack(storage),
    Buffer.from([0]), // No carried stack.
  ]);
}

export function createMenuSwapPeer({ send, column, validateMovement }) {
  let offered = false;
  let pending = false;
  let corrected = false;
  let partialThisClick = false;
  let foreign = false;
  let revision = 1;
  let storage = initial;
  let hotbar = held;
  let swapClicks = 0;
  let lastClick = null;
  const peer = createDirectInteractivePeer({
    send, column, validateMovement,
    onPlayMessage(message) {
      if (message[0] !== 0x12) return false;
      assert.ok(offered && !foreign, 'no player-menu click without an active authoritative snapshot');
      assert.ok(!pending, 'repeated player-menu click before a newer full snapshot');
      assert.deepEqual(message, click(revision, storage, hotbar), 'exact 776 player menu 0 slot 9 / key 1 swap');
      pending = true;
      partialThisClick = false;
      lastClick = Buffer.from(message);
      ++swapClicks;
      return true;
    },
  });

  function sendSnapshot() {
    peer.sendPlay(snapshot(revision, storage, hotbar, corrected));
  }

  return Object.defineProperties(Object.assign(peer, {
    offerSnapshot() {
      assert.ok(peer.complete && !offered && !foreign, 'offer the player snapshot once in active Play');
      sendSnapshot();
      offered = true;
    },
    repeatSnapshot() {
      assert.ok(pending && !partialThisClick && !foreign, 'repeat the original revision before any correction');
      sendSnapshot();
    },
    sendPartialRevision() {
      assert.ok(pending && !partialThisClick && !foreign, 'no pending player-menu click eligible for correction');
      revision = (revision + 1) & 0x7fff;
      const packet = Buffer.concat([Buffer.from([0x14, 0]), varint(revision), indexField(partialSlot), fullStack(partialItem)]);
      peer.sendPlay(packet);
      corrected = true;
      partialThisClick = true;
    },
    applyFullSwap() {
      assert.ok(pending && !foreign, 'no pending player-menu click eligible for a full response');
      if (!partialThisClick) revision = (revision + 1) & 0x7fff;
      [storage, hotbar] = [hotbar, storage];
      sendSnapshot();
      pending = false;
    },
    openForeignScreen() {
      assert.ok(peer.complete && !foreign, 'foreign menu can open at most once after spawn');
      // Open Screen, container 2, generic 9x1, unnamed NBT empty String text component.
      peer.sendPlay(Buffer.from([0x3b, 2, 0, 8, 0, 0]));
      foreign = true;
    },
  }), {
    swapClicks: { enumerable: true, get: () => swapClicks },
    pendingSwap: { enumerable: true, get: () => pending },
    lastClick: { enumerable: true, get: () => lastClick && Buffer.from(lastClick) },
    authority: {
      enumerable: true,
      get: () => offered ? { revision, storage: { ...storage }, hotbar: { ...hotbar }, foreign } : null,
    },
  });
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { test } = await import('node:test');
  const hex = value => Buffer.from(value.replaceAll(' ', ''), 'hex');
  const join = [
    '0102000100050001030805526164696f04746573740005526164696f', '0405526164696f000000000000', '08',
    '0005656e5f75730800017f01000000', '0700', '0580000025', '03', '00ac02',
    '1f40200000000000003ff00000000000004028000000000000433400000000000000',
  ].map(hex);
  const first = hex('12 00 01 00 09 00 02 02 00 09 01 09 03 00 00 00 24 01 01 02 00 00 00');
  const second = hex('12 00 02 00 09 00 02 02 00 09 01 01 02 00 00 00 24 01 09 03 00 00 00');

  function open() {
    const sent = [];
    const peer = createMenuSwapPeer({ send: body => sent.push(body) });
    for (const body of join) peer.receive(body, true);
    return { peer, sent };
  }

  function readContent(body, state) {
    assert.deepEqual(body.subarray(0, 4), Buffer.from([0x12, 0, state, 46]));
    let offset = 4;
    const slots = Array.from({ length: 46 }, () => {
      const count = body.readUInt8(offset++);
      if (!count) return null;
      const itemId = body.readUInt8(offset++);
      assert.equal(body.readUInt16BE(offset), 0);
      offset += 2;
      return { itemId, count };
    });
    assert.deepEqual(body.subarray(offset), Buffer.from([0]));
    return slots;
  }

  test('raw menu0 SWAP requires a newer full authority snapshot before another click', () => {
    const { peer, sent } = open();
    assert.equal(peer.authority, null);
    assert.throws(() => peer.receive(first, true), /without an active authoritative snapshot/);
    peer.offerSnapshot();
    const startSnapshot = sent.at(-1);
    const startSlots = readContent(startSnapshot, 1);
    assert.deepEqual(startSlots[9], { itemId: 1, count: 2 });
    assert.deepEqual(startSlots[36], { itemId: 9, count: 3 });
    assert.equal(startSlots.filter(Boolean).length, 2);
    const initialAuthority = peer.authority;
    const countBeforeClick = sent.length;
    peer.receive(first, true);
    assert.deepEqual(peer.lastClick, first);
    assert.equal(peer.swapClicks, 1);
    assert.ok(peer.pendingSwap);
    assert.equal(sent.length, countBeforeClick, 'click must not trigger an implicit server response');
    assert.deepEqual(peer.authority, initialAuthority, 'pending click is not server authority');

    peer.repeatSnapshot();
    assert.deepEqual(sent.at(-1), startSnapshot);
    assert.throws(() => peer.receive(first, true), /before a newer full snapshot/);
    peer.sendPartialRevision();
    assert.deepEqual(sent.at(-1), hex('14 00 02 00 0a 05 01 00 00'));
    assert.throws(() => peer.receive(second, true), /before a newer full snapshot/);
    assert.equal(peer.swapClicks, 1);
    assert.deepEqual(peer.authority.hotbar, initialAuthority.hotbar);

    peer.applyFullSwap();
    const endSlots = readContent(sent.at(-1), 2);
    assert.deepEqual(endSlots[9], { itemId: 9, count: 3 });
    assert.deepEqual(endSlots[10], { itemId: 1, count: 5 });
    assert.deepEqual(endSlots[36], { itemId: 1, count: 2 });
    assert.equal(endSlots.filter(Boolean).length, 3);
    assert.equal(peer.pendingSwap, false);
    peer.receive(second, true);
    assert.equal(peer.swapClicks, 2);
    assert.deepEqual(peer.lastClick, second);
    peer.applyFullSwap();
    assert.deepEqual(readContent(sent.at(-1), 3)[36], startSlots[36]);
  });

  test('peer fails closed on foreign screens, wrong fields, and coalesced click messages', () => {
    const { peer, sent } = open();
    peer.offerSnapshot();
    const wrongButton = Buffer.from(first);
    wrongButton[5] = 8;
    assert.throws(() => peer.receive(wrongButton, true), /exact 776/);
    assert.throws(() => peer.receive(Buffer.concat([first, first]), true), /exact 776/);
    peer.openForeignScreen();
    assert.deepEqual(sent.at(-1), hex('3b 02 00 08 00 00'));
    assert.equal(peer.authority.foreign, true);
    assert.throws(() => peer.receive(first, true), /without an active authoritative snapshot/);
    assert.equal(peer.swapClicks, 0);
  });
}
