import assert from 'node:assert/strict';
import { test } from 'node:test';
import { deflateSync } from 'node:zlib';
import { createLoginPeer, expectedTrace, loginModes } from './login-relay-peer.mjs';

const identity = Buffer.alloc(16, 0x19);
const handshake = Buffer.from('10008806093132372e302e302e3163dd02', 'hex');
const login = Buffer.concat([Buffer.from('1e000c526164696f46697874757265', 'hex'), identity]);
const replies = ['03', '0005656e5f75730800017f01000000', '0700', '04edcba9876f543211', '0580000025', '03'].map(hex => Buffer.from(hex, 'hex'));

function reply(body, threshold) {
  if (threshold === null) return Buffer.concat([Buffer.from([body.length]), body]);
  const encoded = body.length < threshold
    ? Buffer.concat([Buffer.from([0]), body])
    : Buffer.concat([Buffer.from([body.length]), deflateSync(body)]);
  return Buffer.concat([Buffer.from([encoded.length]), encoded]);
}

for (const mode of loginModes) {
  test(`synthetic peer validates protocol-776 bytes: ${mode}`, () => {
    const sent = [];
    const peer = createLoginPeer(mode, 25565, data => sent.push(data));
    // The peer is independent of the Rust packets and must also accept incoming
    // bytes split at different boundaries than any WebSocket client normally uses.
    const initial = Buffer.concat([handshake, login]);
    peer.receive(initial.subarray(0, 1), true);
    peer.receive(initial.subarray(1), true);
    assert.deepEqual(peer.trace, ['handshake-776-login', 'login-start']);

    if (mode === '/trailing-zlib' || mode === '/encryption') {
      assert.equal(sent.length, 1);
      assert.throws(() => peer.receive(reply(replies[0], mode === '/encryption' ? null : 0), true),
        /must not acknowledge failed login/);
      return;
    }

    const threshold = mode === '/uncompressed' ? null : mode === '/compression-zero' ? 0 : 8;

    if (mode === '/invalid-registry') {
      for (const body of replies.slice(0, -1)) peer.receive(reply(body, threshold), true);
      assert.deepEqual(peer.trace, expectedTrace(mode));
      assert.equal(sent.length, 5);
      assert.throws(() => peer.receive(reply(replies.at(-1), threshold), true), /malformed registry data/);
      return;
    }
    for (const body of replies) peer.receive(reply(body, threshold), true);
    assert.deepEqual(peer.trace, expectedTrace(mode));
    assert.equal(sent.length, threshold === null ? 6 : 5);
    assert.throws(() => peer.receive(reply(replies[0], threshold), true), /unexpected packet/);
  });
}

test('synthetic peer rejects nonbinary and wrong handshake bytes', () => {
  assert.throws(() => createLoginPeer('/uncompressed', 25565, () => {}).receive(handshake, false), /only binary/);
  const wrongHandshake = Buffer.from(handshake);
  wrongHandshake[wrongHandshake.length - 1] = 1; // Status, not Login.
  assert.throws(() => createLoginPeer('/uncompressed', 25565, () => {}).receive(wrongHandshake, true), /enters login/);
});
