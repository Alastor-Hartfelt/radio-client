import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { once } from 'node:events';
import { createServer } from 'node:net';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { runOperatorSmoke } from './local-wisp-operator-smoke.mjs';
import { startLocalWispTcpPeer } from './local-wisp-tcp-peer.mjs';

const command = fileURLToPath(new URL('./local-wisp-operator-smoke.mjs', import.meta.url));

function invoke(args) {
  return new Promise((resolve, reject) => {
    execFile(process.execPath, [command, ...args], { timeout: 22_000, maxBuffer: 8192 }, (error, stdout, stderr) => {
      if (error && typeof error.code !== 'number') reject(error);
      else resolve({ status: error?.code ?? 0, stdout, stderr });
    });
  });
}

test('operator CLI requires explicit consent and a single numeric port before any setup', async () => {
  for (const args of [
    [], ['--backend-port', '25565'], ['--authorized-disposable-backend'],
    ['--authorized-disposable-backend', '--backend-port', '127.0.0.1:25565'],
    ['--authorized-disposable-backend', '--backend-port', '0'],
    ['--authorized-disposable-backend', '--backend-port', '65536'],
    ['--authorized-disposable-backend', '--backend-port', '25565', '--mode', 'interactive'],
    ['--authorized-disposable-backend', '--backend-port', '25565', '--backend-host', 'localhost'],
    ['--authorized-disposable-backend', '--backend-port', '25565', '--backend-port', '25566'],
  ]) {
    const result = await invoke(args);
    assert.equal(result.status, 2);
    assert.equal(result.stdout, '');
    assert.match(result.stderr, /Usage:/);
  }
  const help = await invoke(['--help']);
  assert.equal(help.status, 0);
  assert.match(help.stdout, /--authorized-disposable-backend/);
  await assert.rejects(runOperatorSmoke({ backendPort: 25565 }), /Explicit authorization/);
});

// Opt-in only for the automated browser suite/verification. Even then this
// test selects its own ephemeral synthetic backend; no operator target is used.
const packaged = process.env.RADIO_TEST_OPERATOR_SMOKE === '1';

test('packaged operator harness reports configuration or first pixels via synthetic TCP only',
  { skip: !packaged, timeout: 35_000 }, async t => {
    for (const mode of ['configuration', 'terrain']) {
      const backend = await startLocalWispTcpPeer({ mode });
      try {
        const report = await runOperatorSmoke({ backendPort: backend.port, authorized: true, mode });
        assert.equal(report.ok, true, JSON.stringify(report));
        assert.equal(report.mode, mode);
        assert.equal(report.attemptedProtocol, 776);
        assert.equal(report.greeting, true);
        assert.equal(report.backendConnected, true);
        assert.match(report.browser, /^Chromium /);
        for (const hash of Object.values(report.artifacts)) assert.match(hash, /^[0-9a-f]{64}$/);
        assert.equal(report.stage, mode === 'terrain' ? 'first-column-render' : 'java-configuration');
        assert.equal(backend.connections.length, 1);
        await backend.connections[0].closed;
        assert.equal(backend.connections[0].complete, true);
        assert.equal(backend.connections[0].error, null);
      } finally {
        await backend.close();
      }
    }
  });

test('synthetic backend closing before login makes CLI exit 1 with a bounded failure report',
  { skip: !packaged, timeout: 26_000 }, async t => {
    const sockets = new Set();
    let accepted = 0;
    const peer = createServer(socket => {
      ++accepted;
      sockets.add(socket);
      socket.on('error', () => {});
      socket.on('close', () => sockets.delete(socket));
      socket.once('data', () => socket.end());
    });
    peer.listen(0, '127.0.0.1');
    await once(peer, 'listening');
    t.after(() => new Promise(resolve => {
      for (const socket of sockets) socket.destroy();
      peer.close(resolve);
    }));
    const result = await invoke(['--backend-port', String(peer.address().port), '--authorized-disposable-backend']);
    assert.equal(result.stderr, '');
    assert.equal(result.status, 1, result.stdout);
    const report = JSON.parse(result.stdout);
    assert.equal(report.ok, false);
    assert.equal(report.stage, 'java-exchange', result.stdout);
    assert.equal(report.backendConnected, true);
    assert.equal(accepted, 1);
  });
