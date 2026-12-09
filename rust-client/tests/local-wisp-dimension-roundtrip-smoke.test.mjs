// Unit vectors for the read-only live-operator auditor; no listeners,
// browser startup, files, or backend are used here.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { parseDimensionArgs, wireAudit } from './local-wisp-dimension-roundtrip-smoke.mjs';

const wisp = Buffer.from([2, 1, 0, 0, 0]);
const data = body => Buffer.concat([wisp, Buffer.from([body.length]), body]);
const packet = (...bytes) => Buffer.from(bytes);
const reason = packet(0x26, 13, 0, 0, 0, 0);
const bareReady = packet(0x2c);
const fakeChunkHeader = packet(0x2d, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0);
function namedRealm(name) {
  return Buffer.concat([packet(name.length), Buffer.from(name)]);
}
function teleport(id) {
  const bytes = Buffer.alloc(62);
  bytes.set([0x48, id]);
  [8.5, 1, 12.5].forEach((value, i) => bytes.writeDoubleBE(value, 2 + i * 8));
  bytes.writeFloatBE(180, 50);
  return bytes;
}
function echo() {
  const bytes = Buffer.alloc(34);
  bytes[0] = 0x1f;
  [8.5, 1, 12.5].forEach((value, i) => bytes.writeDoubleBE(value, 1 + i * 8));
  bytes.writeFloatBE(180, 25);
  return bytes;
}
function fixture() {
  const audit = wireAudit();
  const receive = bytes => audit.received(data(bytes));
  const send = bytes => audit.sent(data(bytes));
  send(packet(0)); send(packet(0)); // Pre-compression handshake frames skipped by audit.
  receive(packet(2)); // Simulation of passed Login Success in an uncompressed fixture.
  receive(packet(3)); // Configuration Finish.
  receive(Buffer.concat([packet(0x31, 0, 0, 0, 23, 0, 0, 20, 8, 6, 0, 1, 0, 0),
    namedRealm('minecraft:overworld')])); // Legal empty advertised list; Common Spawn exact.
  return { audit, receive, send };
}

test('operator verifies an explicitly authorized, canonical numeric loopback port before setup', () => {
  const flag = '--authorize-disposable-dimension-backend';
  assert.deepEqual(parseDimensionArgs(['--backend-port', '30266', flag]), { backendPort: 30266, authorized: true });
  for (const args of [
    ['--backend-port', '30266'], ['--backend-port', '127.0.0.1', flag],
    ['--backend-port', '030266', flag], ['--backend-port', '65536', flag],
    ['--backend-port', '30266', flag, flag], ['--backend-port', '30266', '--url', flag],
  ]) assert.throws(() => parseDimensionArgs(args));
});

test('two exact pending teleports drain FIFO; readiness is bare, current and once', () => {
  const { audit, receive, send } = fixture();
  receive(fakeChunkHeader);
  receive(teleport(1));
  receive(teleport(2));
  receive(reason);
  assert.throws(() => receive(teleport(3)), 'two correction bound');
  assert.throws(() => send(packet(0, 2)), 'cannot acknowledge the second pose first');
  assert.throws(() => send(bareReady), 'no early readiness before both echoes');
  send(packet(0, 1)); send(echo());
  assert.throws(() => send(bareReady), 'ready must not bypass second pending echo');
  send(packet(0, 2)); send(echo());
  assert.throws(() => send(packet(0x2c, 0)), 'ready payload must be empty');
  send(bareReady);
  assert.throws(() => send(bareReady), 'cannot repeat readiness for the same realm');
  assert.throws(() => send(packet(0x3f, 0)), 'read-only fixture forbids swing writes');

  const nether = Buffer.concat([packet(0x52, 1), namedRealm('minecraft:the_nether')]);
  receive(nether);
  receive(teleport(3));
  send(packet(0, 3)); send(echo());
  assert.throws(() => send(bareReady), 'old readiness reason and old chunk cannot authorize new realm');
  receive(reason);
  assert.throws(() => send(bareReady), 'matching feet column must arrive in the new realm');
  receive(fakeChunkHeader);
  receive(reason);
  send(bareReady);
  assert.deepEqual(audit.epochs.map(e => [e.ready, e.corrections, e.echo]), [[1, 2, 2], [1, 1, 1]]);
});

test('a completed teleport ID cannot be reused within the same realm', () => {
  const { receive, send } = fixture();
  receive(teleport(1));
  send(packet(0, 1)); send(echo());
  assert.throws(() => receive(teleport(1)));
  receive(teleport(2));
  send(packet(0, 2)); send(echo());
});
