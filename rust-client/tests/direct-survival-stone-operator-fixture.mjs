// Synthetic Direct v5 / Java 26.2 fixed-profile one-shot Survival stone removal.
// Never accepts an operator endpoint. The browser binding is an integration
// assumption; --wire-only exercises the independent expected vectors.
import assert from 'node:assert/strict';
import { once } from 'node:events';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { setTimeout as delay } from 'node:timers/promises';
import { test } from 'node:test';

const HOST = '127.0.0.1', PAGE = '/local-direct-survival-stone.html';
const JS = '/pkg/radio_rust_web.js', WASM = '/pkg/radio_rust_web_bg.wasm';
const BINDING = 'probe_eagler_local_survival_stone';
const PROFILE = Buffer.from('RadioFixture'), PEER_PROFILE = Buffer.from('Radio');
const POSE = [8.5, 1, 11.5];
const POS = Buffer.from('0000020000008001', 'hex'); // (8,1,8)
const ACTIONS = ['290000000200000080010301', '3f00',
  '290100000200000080010000', '290000000200000080010302', '3f00',
  '290200000200000080010303'].map(hex => Buffer.from(hex, 'hex'));
const AIR = Buffer.concat([Buffer.from([8]), POS, Buffer.from([0])]);
const ACK = seq => Buffer.from([4, seq]);
const HELD = Buffer.from([0x69, 0]);
const INVENTORY = Buffer.from([0x12, 0, 1, 46, ...Array(36).fill(0),
  1, 0xb7, 7, 0, 0, ...Array(10).fill(0)]);
const ACK_FIRST = process.argv.includes('--ack-first');
const board = '<!doctype html><p id="status"></p><canvas id="game" tabindex="0" style="display:block;width:640px;height:410px"></canvas>';

function column() {
  const blocks = Buffer.alloc(2048);
  for (let z = 0; z < 16; ++z) blocks.writeBigUInt64BE(0x1111111111111111n, z * 8);
  blocks.writeBigUInt64BE(0x222222n << 20n, (16 + 8) * 8);
  blocks.writeBigUInt64BE(0x220222n << 20n, (32 + 8) * 8);
  const counters = Buffer.alloc(4);
  counters.writeUInt16BE(267);
  const section = Buffer.concat([counters, Buffer.from([4, 3, 0, 9, 1]), blocks, Buffer.alloc(2)]);
  return Buffer.concat([Buffer.from([0x2d]), Buffer.alloc(9),
    Buffer.from([0x80 | (section.length & 127), section.length >> 7]), section, Buffer.alloc(7)]);
}

function exactAction(index, bytes) {
  assert.ok(index < ACTIONS.length, 'replayed or additional action');
  assert.deepEqual(bytes, ACTIONS[index], 'exact one START/Swing/ABORT then a fresh START/Swing/FINISH');
}

if (process.argv.includes('--wire-only')) {
  test('independent Survival 776 action and authority vectors', () => {
    const position = Buffer.alloc(8);
    position.writeBigUInt64BE((8n << 38n) | (8n << 12n) | 1n);
    const dig = (phase, face, seq) => Buffer.concat([Buffer.from([0x29, phase]), position, Buffer.from([face, seq])]);
    [dig(0,3,1), Buffer.from([0x3f,0]), dig(1,0,0), dig(0,3,2), Buffer.from([0x3f,0]), dig(2,3,3)]
      .forEach((bytes, i) => exactAction(i, bytes));
    assert.throws(() => exactAction(2, dig(2,3,2)));
    assert.throws(() => exactAction(5, dig(2,3,2)));
    assert.throws(() => exactAction(6, dig(0,3,4)));
    assert.deepEqual(ACK(0), Buffer.from('0400', 'hex'));
    assert.deepEqual(ACK(3), Buffer.from('0403', 'hex'));
    assert.deepEqual(AIR, Buffer.from('08000002000000800100', 'hex'));
    assert.deepEqual(INVENTORY.subarray(40,45), Buffer.from('01b7070000', 'hex'));
    assert.deepEqual(INVENTORY.subarray(45), Buffer.alloc(10));
  });
}
