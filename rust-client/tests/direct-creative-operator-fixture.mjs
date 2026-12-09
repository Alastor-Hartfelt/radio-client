// Synthetic loopback-only fixture for the strictly scoped Direct creative operator.
import assert from 'node:assert/strict';
import { once } from 'node:events';
import { createServer } from 'node:http';
import { WebSocketServer } from 'ws';
import { createDirectInteractivePeer } from './direct-interactive-peer.mjs';
import { runDirectCreativeSmoke } from './local-direct-creative-break-smoke.mjs';
const HOST = '127.0.0.1';
const http = createServer((_request, response) => response.writeHead(404).end());
const relay = new WebSocketServer({ noServer: true, maxPayload: 4096 });
let authorizedUpgrades = 0;
let rejectedUpgrades = 0;
let browserOrigin;
http.on('upgrade', (request, socket, head) => {
  if (request.socket.remoteAddress !== HOST || request.headers.host !== `${HOST}:${http.address().port}` ||
      request.url !== '/' || request.method !== 'GET' || authorizedUpgrades !== 0 ||
      !/^http:\/\/127\.0\.0\.1:[1-9][0-9]{0,4}$/.test(request.headers.origin ?? '') ||
      request.headers.origin === `http://${request.headers.host}`) {
    rejectedUpgrades++;
    socket.destroy();
    return;
  }
  browserOrigin = request.headers.origin;
  authorizedUpgrades++;
  relay.handleUpgrade(request, socket, head, client => relay.emit('connection', client));
});
const watchdog = setTimeout(() => {
  console.error('Synthetic Direct creative fixture exceeded its 30-second deadline');
  process.exit(1);
}, 30_000);
const full = Buffer.from('RadioFixture'), simple = Buffer.from('Radio');
let connections = 0, starts = 0, swings = 0;
let peerFailures = 0, acks = 0, airUpdates = 0, crossed = false;
const START = Buffer.from('290000000200000080010301', 'hex');
const SWING = Buffer.from([0x3f, 0]);
const ACK = Buffer.from([4, 1]);
const AIR = Buffer.from('08000002000000800100', 'hex');
function column() {
  const blocks = Buffer.alloc(2048);
  // Complete grass floor at y=0; stone at x=5..10,z=8 on y=1 and y=2,
  // except upper [8,2,8] is air. Only [8,1,8] will be removed.
  for (let z = 0; z < 16; ++z) blocks.writeBigUInt64BE(0x1111111111111111n, z * 8);
  blocks.writeBigUInt64BE(0x222222n << 20n, (16 + 8) * 8);
  blocks.writeBigUInt64BE(0x220222n << 20n, (32 + 8) * 8);
  const counters = Buffer.alloc(4);
  counters.writeUInt16BE(267);
  const section = Buffer.concat([counters, Buffer.from([4, 3, 0, 9, 1]), blocks, Buffer.alloc(2)]);
  const length = Buffer.from([0x80 | (section.length & 127), section.length >> 7]);
  return Buffer.concat([Buffer.from([0x2d]), Buffer.alloc(9), length, section, Buffer.alloc(7)]);
}
relay.on('connection', socket => {
  ++connections;
  const peer = createDirectInteractivePeer({
    column,
    validateMovement({ x, y, z, onGround }) {
      if (!onGround || Math.abs(x - 8.5) >= 0.002 || Math.abs(y - 1) >= 0.002 || z < 7 || z > 12.5) return false;
      if (z < 9.29 && (acks !== 1 || airUpdates !== 1)) return false;
      if (z < 7.76) crossed = true;
      return true;
    },
    send(bytes) {
      if (peer.trace.length === 2 && bytes[0] === 5) {
        bytes=Buffer.concat([Buffer.from([5,full.length]),full,bytes.subarray(7)]);
      } else if (bytes[0]===0x48) {
        bytes=Buffer.from(bytes); bytes.writeDoubleBE(8.5,3); bytes.writeDoubleBE(12.5,19); bytes.writeFloatBE(22,55);
      }
      socket.send(bytes);
    },
  });
  socket.on('error', () => { peerFailures++; });
  socket.on('message',(bytes,binary)=>{
    try {
      assert.ok(binary && Buffer.isBuffer(bytes) && bytes.length);
      const n = peer.trace.length;
      if (!n) {
        assert.deepEqual(bytes.subarray(-full.length-2),Buffer.concat([Buffer.from([0,full.length]),full]));
        bytes=Buffer.concat([bytes.subarray(0,-full.length-1),Buffer.from([simple.length]),simple]);
      } else if (n===1) {
        assert.deepEqual(bytes,Buffer.concat([Buffer.from([4,full.length]),full,Buffer.alloc(6)]));
        bytes=Buffer.concat([Buffer.from([4,simple.length]),simple,Buffer.alloc(6)]);
      } else if(n===8 && bytes[0]===0x1f) {
        assert.equal(bytes.length, 34);
        assert.deepEqual([1, 9, 17].map(offset => bytes.readDoubleBE(offset)), [8.5, 1, 12.5]);
        assert.equal(bytes.readFloatBE(29), 22);
        bytes = Buffer.from(bytes);
        bytes.writeDoubleBE(8, 1);
        bytes.writeDoubleBE(12, 17);
        bytes.writeFloatBE(0, 29);
      }
      if (n>=9 && bytes[0]===0x29) {
        assert.equal(++starts,1);
        assert.ok(bytes.equals(START));
      } else if (n>=9 && bytes[0]===0x3f) {
        assert.equal(starts, 1);
        assert.equal(++swings, 1);
        assert.ok(bytes.equals(SWING));
        socket.send(ACK);
        ++acks;
        socket.send(AIR);
        ++airUpdates;
      } else {
        peer.receive(bytes,binary);
      }
    } catch { peerFailures++; socket.close(1002); }
  });
});
try {
  http.listen(0, HOST);
  await once(http, 'listening');
  const result = await runDirectCreativeSmoke({ proxyPort: http.address().port, authorized: true });
  assert.equal(peerFailures, 0);
  assert.equal(rejectedUpgrades, 0);
  assert.equal(authorizedUpgrades, 1);
  assert.equal(connections, 1);
  assert.ok(browserOrigin);
  assert.equal(result.ok, true, `Synthetic Direct creative operator failed at ${result.stage}`);
  assert.deepEqual([starts, swings, acks, airUpdates], [1, 1, 1, 1]);
  assert.ok(crossed && result.witness.wall && result.witness.passed && result.witness.changedPixels > 500);
  assert.equal(result.witness.sockets, 1);
  // Passage does not imply a normal close or a real proxy/server audit.
  console.log('Synthetic Direct creative operator: one scoped break, authoritative ACK and air, visible opening, grounded passage on one socket.');
} finally {
  for (const socket of relay.clients) socket.terminate();
  await new Promise(resolve => relay.close(resolve));
  if (http.listening) {
    http.closeAllConnections();
    await new Promise(resolve => http.close(resolve));
  }
  clearTimeout(watchdog);
}
