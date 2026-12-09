import assert from 'node:assert/strict';
import test from 'node:test';
import { parseCreativeBreakArgs, runCreativeBreakSmoke } from './local-wisp-creative-break-smoke.mjs';

const flag = '--authorize-one-creative-stone-break';
const port = '--backend-port';

test('accepts only a canonical numeric port and the Creative-specific opt-in', () => {
  assert.deepEqual(parseCreativeBreakArgs(['--help']), { help: true });
  for (const n of [1024, 25565, 65535]) {
    const expected = { backendPort: n, authorized: true };
    assert.deepEqual(parseCreativeBreakArgs([port, String(n), flag]), expected);
    assert.deepEqual(parseCreativeBreakArgs([flag, port, String(n)]), expected);
  }
  for (const input of [
    [], [flag], [port, '25565'], [port, '25565', '--authorized-disposable-backend'],
    [port, '25565', flag, flag], [port, '25565', port, '25566', flag],
    [port, '1023', flag], [port, '65536', flag], [port, '025565', flag],
    [port, '1e4', flag], [port, '25565 ', flag], [port, 'localhost', flag],
    [port, '127.0.0.1:25565', flag], [port, 'ws://127.0.0.1:25565/', flag],
    [port, '25565', flag, '--help'],
  ]) {
    assert.throws(() => parseCreativeBreakArgs(input), input.join(' '));
  }
});

test('programmatic entry rejects before opening artifacts or sockets', async () => {
  for (const input of [
    { backendPort: 25565, authorized: 'true' },
    { backendPort: 25565, authorized: false },
    { backendPort: '25565', authorized: true },
    { backendPort: Infinity, authorized: true },
  ]) {
    await assert.rejects(runCreativeBreakSmoke(input), /authorization|numeric port/i);
  }
});
