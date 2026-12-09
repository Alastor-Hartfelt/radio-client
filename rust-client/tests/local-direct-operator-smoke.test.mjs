import assert from 'node:assert/strict';
import test from 'node:test';
import { parseDirectOperatorArgs, runDirectOperatorSmoke } from './local-direct-operator-smoke.mjs';

const port = '--proxy-port';
const authorizes = '--authorize-disposable-direct-backend';

test('Direct operator accepts only one canonical numeric port and an exact opt-in', () => {
  assert.deepEqual(parseDirectOperatorArgs(['--help']), { help: true });
  for (const n of [1, 25565, 65535]) {
    const approved = { proxyPort: n, authorized: true };
    assert.deepEqual(parseDirectOperatorArgs([port, String(n), authorizes]), approved);
    assert.deepEqual(parseDirectOperatorArgs([authorizes, port, String(n)]), approved);
  }
  for (const flags of [
    [], [authorizes], [port, '25565'], [port, '25565', '--authorized-disposable-backend'],
    [port, '25565', authorizes, authorizes], [port, '25565', port, '25566', authorizes],
    [port, '0', authorizes], [port, '65536', authorizes], [port, '01', authorizes],
    [port, '1.5', authorizes], [port, '1e4', authorizes], [port, '25565 ', authorizes],
    [port, 'localhost', authorizes], [port, '127.0.0.1:25565', authorizes],
    [port, 'ws://127.0.0.1:25565/', authorizes], [port, '25565', authorizes, '--help'],
  ]) assert.throws(() => parseDirectOperatorArgs(flags), flags.join(' '));
});

test('programmatic Direct operator rejects invalid consent and port before reading artifacts', async () => {
  for (const options of [
    { proxyPort: 25565 }, { proxyPort: 25565, authorized: 'true' },
    { proxyPort: 25565, authorized: false }, { proxyPort: '25565', authorized: true },
    { proxyPort: Infinity, authorized: true },
  ]) {
    await assert.rejects(runDirectOperatorSmoke(options), /authorization|numeric loopback proxy port/i);
  }
});
