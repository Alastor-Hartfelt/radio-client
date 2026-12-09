// Synthetic Direct v5 / Java 26.2 fixed-profile one-shot Survival selection.
// Never accepts an operator endpoint. The browser binding is an integration
// assumption; --wire-only exercises the independent expected vectors.
import assert from 'node:assert/strict';
import { once } from 'node:events';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { setTimeout as delay } from 'node:timers/promises';
import { test } from 'node:test';
import { createDirectInteractivePeer } from './direct-interactive-peer.mjs';

const HOST = '127.0.0.1', PAGE = '/local-direct-survival-hotbar.html';
const JS = '/pkg/radio_rust_web.js', WASM = '/pkg/radio_rust_web_bg.wasm';
const BINDING = 'probe_eagler_local_survival_hotbar';
const PROFILE = Buffer.from('RadioFixture'), PEER_PROFILE = Buffer.from('Radio');
const SELECT_SECOND = Buffer.from([0x35, 0, 1]);
const HELD_FIRST = Buffer.from([0x69, 0]), HELD_SECOND = Buffer.from([0x69, 1]);
const INVENTORY = Buffer.from([
  0x12, 0, 1, 46, ...Array(36).fill(0),
  1, 0xb7, 7, 0, 0, // menu slot36: one stock stone pickaxe, no components
  1, 0xad, 7, 0, 0, // menu slot37: one stock wooden pickaxe, no components
  ...Array(9).fill(0), // eight other menu cells plus cursor
]);
const board = '<!doctype html><p id="status"></p><button id="off-focus">Outside game</button><canvas id="game" tabindex="0" style="display:block;width:640px;height:390px"></canvas>';

function exactSelection(bytes) {
  assert.deepEqual(bytes, SELECT_SECOND, 'one exact signed-short Select Hotbar index one');
}

if (process.argv.includes('--wire-only')) {
  test('independent exact 776 Survival selection and inventory input vectors', () => {
    exactSelection(Buffer.from('350001', 'hex'));
    for (const wrong of ['3501', '350000', '350002', '35000100', '6901', '380001'])
      assert.throws(() => exactSelection(Buffer.from(wrong, 'hex')));
    assert.deepEqual(HELD_FIRST, Buffer.from('6900', 'hex'));
    assert.deepEqual(HELD_SECOND, Buffer.from('6901', 'hex'));
    assert.deepEqual(INVENTORY.subarray(0, 4), Buffer.from([0x12, 0, 1, 46]));
    assert.deepEqual(INVENTORY.subarray(40, 50), Buffer.from('01b707000001ad070000', 'hex'));
    assert.deepEqual(INVENTORY.subarray(50), Buffer.alloc(9));
  });
}
