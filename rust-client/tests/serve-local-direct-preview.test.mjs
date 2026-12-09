import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { get } from 'node:http';
import { cp, mkdir, mkdtemp, rm, symlink, writeFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { test } from 'node:test';
import WebSocket, { WebSocketServer } from 'ws';

const script = new URL('./serve-local-direct-preview.mjs', import.meta.url);
const require = createRequire(import.meta.url);

test('disposable preview needs authorization and a canonical proxy port before setup', { timeout: 8000 }, async () => {
  for (const args of [[], ['--proxy-port=80'], ['--authorize-disposable-preview', '--proxy-port=0'],
    ['--authorize-disposable-preview', '--proxy-port=080'], ['--authorize-disposable-preview', '--proxy-port=65536'],
    ['--authorize-disposable-preview', '--proxy-port=+80'], ['--authorize-disposable-preview', '--proxy-port=80', '--extra']]) {
    const child = spawn(process.execPath, [script.pathname, ...args], { stdio: ['ignore', 'pipe', 'pipe'] });
    let err = '', out = '';
    child.stderr.on('data', chunk => { err += String(chunk); });
    child.stdout.on('data', chunk => { out += String(chunk); });
    assert.deepEqual(await once(child, 'close'), [1, null]);
    assert.equal(out, '');
    assert.match(err, /^Pass --authorize-disposable-preview --proxy-port=/);
  }
});

test('exact loopback page forwards binary only and never launders an upstream failure', { timeout: 16000 }, async () => {
  const root = await mkdtemp(join(tmpdir(), 'direct-preview-adapter-'));
  const deps = join(root, 'node_modules');
  await mkdir(deps);
  await symlink(join(require.resolve('ws/package.json'), '..'), join(deps, 'ws'), 'dir');
  await mkdir(join(root, 'tests'));
  await cp(script, join(root, 'tests', 'serve-local-direct-preview.mjs'));
  await mkdir(join(root, 'site', 'pkg'), { recursive: true });
  const assets = new Map([
    ['/local-preview.html', '<!doctype html><title>Local</title>'],
    ['/local-preview.js', '// local script'],
    ['/webgpu.js', '// local renderer helper'],
    ['/pkg/radio_rust_web.js', '// package script'],
    ['/pkg/radio_rust_web_bg.wasm', Buffer.from([0, 97, 115, 109])],
  ]);
  for (const [path, bytes] of assets) await writeFile(join(root, 'site', path), bytes);
  const peer = new WebSocketServer({ host: '127.0.0.1', port: 0, path: '/' });
  await once(peer, 'listening');
  const child = spawn(process.execPath, [join(root, 'tests', 'serve-local-direct-preview.mjs'),
    '--authorize-disposable-preview', '--proxy-port=' + peer.address().port], { stdio: ['ignore', 'pipe', 'pipe'] });
  const clients = [];
  let stderr = '', requests = 0;
  child.stderr.on('data', chunk => { stderr += String(chunk); });
  peer.on('connection', () => ++requests);
  try {
    const [output] = await once(child.stdout, 'data');
    const page = new URL(String(output).trim());
    assert.equal(page.hostname, '127.0.0.1');
    assert.notEqual(page.port, String(peer.address().port));
    assert.equal(page.pathname, '/local-preview.html');
    for (const [path, bytes] of assets) {
      const response = await fetch(new URL(path, page));
      assert.equal(response.status, 200);
      assert.deepEqual(Buffer.from(await response.arrayBuffer()), Buffer.from(bytes));
      assert.equal(response.headers.get('x-content-type-options'), 'nosniff');
      assert.match(response.headers.get('content-security-policy'), /connect-src http:\/\/127\.0\.0\.1:\d+\/pkg\/radio_rust_web_bg\.wasm ws:\/\/127\.0\.0\.1:\d+\/local-direct-preview;/);
    }
    // Exact request-target tests must not rely on fetch's URL
    // serialization, which can remove an empty query on Node 22.
    function rawStatus(path) {
      return new Promise((resolve, reject) => {
        get({ host: page.hostname, port: page.port, path, agent: false }, response => {
          response.resume();
          response.once('end', () => resolve(response.statusCode));
          response.once('error', reject);
        }).once('error', reject);
      });
    }
    assert.equal(await rawStatus('/local-preview.html'), 200);
    for (const path of ['/', '/index.html', '/local-preview.html?', '/local-preview.js?x=1', '/webgpu.js?', '/webgpu.js?x=1', '/local-direct-preview']) {
      assert.equal(await rawStatus(path), 404, 'exact request-target ' + path);
    }
    assert.equal((await fetch(page, { headers: { Origin: 'http://127.0.0.1:1' } })).status, 403);
    assert.equal(requests, 0, 'loading packaged files must not dial the proxy');

    const wsURL = path => new URL(path, page.href.replace(/^http:/, 'ws:'));
    function dial(path, options = { origin: page.origin }) {
      const client = new WebSocket(wsURL(path), options);
      clients.push(client);
      client.on('error', () => {});
      return client;
    }
    async function rejected(path, options) {
      const client = dial(path, options);
      const code = await new Promise(resolve => client.once('close', resolve));
      assert.equal(code, 1006);
    }
    const path = '/local-direct-preview';
    await rejected(path + '?other', undefined);
    await rejected('/wrong', undefined);
    await rejected(path, {});
    await rejected(path, { origin: 'http://127.0.0.1:1' });
    await rejected(path, { origin: page.origin, headers: { Host: 'localhost:' + page.port } });
    assert.equal(requests, 0);

    async function pair() {
      const connected = once(peer, 'connection');
      const browser = dial(path);
      await once(browser, 'open');
      return [browser, (await connected)[0]];
    }
    {
      const [browser, proxy] = await pair();
      assert.equal(requests, 1);
      await rejected(path, undefined);
      assert.equal(requests, 1, 'only a single owner can dial the fixed proxy');
      const first = Buffer.from([1, 2, 0, 255]), second = Buffer.from([8]), back = Buffer.from([9, 0, 255, 4]);
      const received = [];
      proxy.on('message', (bytes, binary) => { assert.equal(binary, true); received.push(bytes); });
      const proxyFirst = once(proxy, 'message');
      browser.send(first);
      browser.send(second);
      await proxyFirst;
      const browserNext = once(browser, 'message');
      proxy.send(back);
      assert.deepEqual(await browserNext, [back, true]);
      assert.deepEqual(received, [first, second], 'boundaries and bytes preserved independently');
      const closed = once(browser, 'close');
      proxy.terminate();
      const [code, reason] = await closed;
      assert.equal(code, 1011, 'abnormal upstream termination cannot masquerade as normal');
      assert.equal(reason.length, 0);
    }
    await delay(600); // predecessor owner has either fully closed or hit close grace.
    {
      const [browser, proxy] = await pair();
      const closed = once(browser, 'close');
      proxy.close(1000, 'do not reflect server-provided close text');
      const [code, reason] = await closed;
      assert.equal(code, 1000);
      assert.equal(reason.length, 0);
    }
    await delay(600);
    {
      const [browser, proxy] = await pair();
      const received = [];
      proxy.on('message', bytes => received.push(bytes));
      const closed = once(browser, 'close');
      browser.send('must not forward text');
      const [code] = await closed;
      assert.equal(code, 1011);
      assert.deepEqual(received, []);
    }
    assert.equal(stderr, '');
  } finally {
    for (const socket of clients) socket.terminate();
    for (const socket of peer.clients) socket.terminate();
    peer.close();
    if (child.exitCode === null && child.signalCode === null) {
      const closed = once(child, 'close');
      child.kill();
      await closed;
    }
    await rm(root, { recursive: true, force: true });
  }
});
