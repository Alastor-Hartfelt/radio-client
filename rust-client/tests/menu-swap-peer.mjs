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
