// Node TCP adapter for the existing independent Java 26.2 fixture peer.
// A literal loopback-only listener, not Minecraft server software or evidence
// of multiplayer compatibility. No credentials, DNS, or outgoing sockets.
import { createServer } from 'node:net';
import { createLoginPeer, expectedTrace } from './login-relay-peer.mjs';

import { wispMetadataBodies } from './wisp-play-metadata.mjs';
import { fixtureOverworldDimension } from './network-terrain-peer.mjs';

const HOST = '127.0.0.1';
const VIRTUAL_HOST = 'radio-fixture.invalid';
const VIRTUAL_PORT = 25565;
const COMPRESSION_MODE = '/compression-mixed';
const MAX_CONNECTIONS = 8;
const MAX_READ_BYTES = 4096;
const MAX_INBOUND_BYTES = 16 * 1024;
const MAX_OUTBOUND_BYTES = 256 * 1024;
const MAX_BUFFERED_OUTBOUND_BYTES = 64 * 1024;
const IDLE_MS = 10_000;
const LIFETIME_MS = 20_000;

/**
 * Test-only synthetic backend for startLocalWispRelay. The actual bound TCP
 * port is ephemeral; the protocol checks the virtual host/port sent by Radio.
 * Exposes only verified packet labels and fixed error descriptions, never bytes.
 */
export async function startLocalWispTcpPeer({ mode = 'terrain' } = {}) {
  if (!['terrain', 'configuration', 'metadata', 'malformed-metadata', 'overworld-terrain'].includes(mode)) {
    throw new RangeError('TCP fixture mode must be a supported synthetic scenario');
  }
  const terrain = mode !== 'configuration';
  const metadata = mode === 'metadata' || mode === 'malformed-metadata';
  const traceLength = expectedTrace(COMPRESSION_MODE, terrain).length;
  const connections = [];
  let active;
  let stopping = false;

  const server = createServer(socket => {
    if (stopping || active || socket.remoteAddress !== HOST || connections.length >= MAX_CONNECTIONS) {
      socket.destroy();
      return;
    }
    active = socket;
    socket.setNoDelay(true);
    socket.setTimeout(IDLE_MS);
    let error = null;
    let peer;
    let totalIn = 0;
    let totalOut = 0;
    let pendingWrites = 0;
    let done;
    const closed = new Promise(resolve => { done = resolve; });

    function fail(message) {
      error ??= message;
      socket.destroy();
    }
    function complete() {
      return error === null && peer.trace.length === traceLength && pendingWrites === 0;
    }
    const lifetime = setTimeout(() => fail('synthetic TCP lifetime exceeded'), LIFETIME_MS);
    socket.on('error', () => fail('synthetic TCP socket failed'));
    socket.on('timeout', () => fail('synthetic TCP idle timeout'));
    socket.once('close', () => {
      clearTimeout(lifetime);
      if (!complete() && error === null) error = 'synthetic TCP closed before exchange completed';
      if (active === socket) active = undefined;
      done();
    });

    function send(chunk) {
      if (socket.destroyed || chunk.length === 0 || chunk.length > MAX_OUTBOUND_BYTES - totalOut
          || chunk.length > MAX_BUFFERED_OUTBOUND_BYTES - socket.writableLength) {
        fail('synthetic TCP output limit exceeded');
        return;
      }
      totalOut += chunk.length;
      pendingWrites += 1;
      socket.write(chunk, writeError => {
        pendingWrites -= 1;
        if (writeError) fail('synthetic TCP write failed');
      });
    }

    let releaseTerrain;
    const stageMetadata = metadata ? (sendBody, sendTerrain) => {
      for (const body of wispMetadataBodies(mode === 'malformed-metadata')) sendBody(body);
      if (mode === 'metadata') releaseTerrain = sendTerrain;
    } : undefined;
    peer = createLoginPeer(COMPRESSION_MODE, VIRTUAL_PORT, send, VIRTUAL_HOST, terrain,
      terrain, false, stageMetadata, mode === 'overworld-terrain' ? fixtureOverworldDimension : undefined);
    connections.push(Object.freeze({
      get trace() { return [...peer.trace]; },
      get error() { return error; },
      get complete() { return complete(); },
      releaseTerrain() {
        if (!releaseTerrain || socket.destroyed) throw new Error('synthetic terrain is not available');
        const release = releaseTerrain;
        releaseTerrain = undefined;
        release();
      },
      closed,
    }));

    socket.on('data', chunk => {
      if (socket.destroyed) return;
      if (chunk.length > MAX_READ_BYTES || chunk.length > MAX_INBOUND_BYTES - totalIn) {
        fail('synthetic TCP input limit exceeded');
        return;
      }
      totalIn += chunk.length;
      try {
        // The original fixture decoder already consumes split/coalesced Java
        // TCP frames. Node gives us bytes, not WebSocket messages, here.
        peer.receive(chunk, true);
      } catch {
        fail(`invalid protocol-776 fixture input after ${peer.trace.length} verified packets`);
      }
    });
  });
  // Only one concurrent socket, with bounded sequential reconnect history.
  server.maxConnections = 1;
  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, HOST, () => {
      server.removeListener('error', reject);
      resolve();
    });
  });

  let closing;
  return Object.freeze({
    port: server.address().port,
    get connections() { return [...connections]; },
    close() {
      if (closing) return closing;
      stopping = true;
      active?.destroy();
      closing = new Promise(resolve => server.close(resolve));
      return closing;
    },
  });
}
