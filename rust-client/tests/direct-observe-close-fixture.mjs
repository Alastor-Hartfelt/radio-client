// Synthetic early-close negative. Never shortens or claims a sustained observation.
import assert from 'node:assert/strict';
import { once } from 'node:events';
import { createServer } from 'node:http';
import { WebSocketServer } from 'ws';
import { createDirectInteractivePeer } from './direct-interactive-peer.mjs';
import { runDirectObserveSmoke } from './local-direct-observe-smoke.mjs';
const HOST = '127.0.0.1';
const http = createServer((_request, response) => response.writeHead(404).end());
const relay = new WebSocketServer({ noServer: true, maxPayload: 4096 });
let authorizedUpgrades = 0;
let rejectedUpgrades = 0;
let abortTimer;
let sawAbortClose = false;
http.on('upgrade', (request, socket, head) => {
  if (request.socket.remoteAddress !== HOST || request.headers.host !== `${HOST}:${http.address().port}` ||
      request.url !== '/' || request.method !== 'GET' || authorizedUpgrades !== 0) {
    rejectedUpgrades++;
    socket.destroy();
    return;
  }
  authorizedUpgrades++;
  relay.handleUpgrade(request, socket, head, client => relay.emit('connection', client));
});
const watchdog = setTimeout(() => {
  console.error('Synthetic Direct early-close fixture exceeded its 30-second deadline');
  process.exit(1);
}, 30_000);
const full = Buffer.from('RadioFixture'), simple = Buffer.from('Radio');
let connections = 0, premature = false, intendedWall = false, sentSecond = false;
let peerFailures = 0;
function column() {
  const blocks = Buffer.alloc(2048);
  for (let z=0; z<16; ++z) blocks.writeBigUInt64BE(0x1111111111111111n,z*8);
  for (const y of [1,2]) blocks.writeBigUInt64BE(0x222222n << 20n,(y*16+8)*8);
  const c = Buffer.alloc(4); c.writeUInt16BE(268);
  const s = Buffer.concat([c,Buffer.from([4,3,0,9,1]),blocks,Buffer.alloc(2)]);
  return Buffer.concat([Buffer.from([0x2d]),Buffer.alloc(9),Buffer.from([0x80|(s.length&127),s.length>>7]),s,Buffer.alloc(7)]);
}
relay.on('connection', socket => {
  ++connections;
  const peer = createDirectInteractivePeer({
    column,
    validateMovement({x,y,z,onGround}) { return Math.abs(x-8.5)<.002 && Math.abs(y-1)<.002 && z>=9.29 && z<=12.5 && onGround; },
    send(bytes) {
      if (peer.trace.length === 2 && bytes[0] === 5) {
        bytes=Buffer.concat([Buffer.from([5,full.length]),full,bytes.subarray(7)]);
      } else if (bytes[0]===0x48) {
        bytes=Buffer.from(bytes); bytes.writeDoubleBE(8.5,3); bytes.writeDoubleBE(12.5,19);
      }
      socket.send(bytes);
    },
  });
  socket.on('error', () => { peerFailures++; });
  socket.on('close', code => {
    clearTimeout(abortTimer);
    sawAbortClose = code === 1011;
  });
  socket.on('message',(bytes,binary)=>{
    try {
      const n=peer.trace.length;
      if (!n) {
        assert.deepEqual(bytes.subarray(-full.length-2),Buffer.concat([Buffer.from([0,full.length]),full]));
        bytes=Buffer.concat([bytes.subarray(0,-full.length-1),Buffer.from([simple.length]),simple]);
      } else if (n===1) {
        assert.deepEqual(bytes,Buffer.concat([Buffer.from([4,full.length]),full,Buffer.alloc(6)]));
        bytes=Buffer.concat([Buffer.from([4,simple.length]),simple,Buffer.alloc(6)]);
      } else if(n===8 && bytes[0]===0x1f) {
        bytes=Buffer.from(bytes); bytes.writeDoubleBE(8,1); bytes.writeDoubleBE(12,17);
      }
      peer.receive(bytes,binary);
      if(peer.keepAliveReplies===1 && !sentSecond && peer.movement.some(m=>m.collided)) {
        intendedWall=true; sentSecond=true; peer.keepAlive();
      } else if (peer.keepAliveReplies===2 && !premature) {
        premature=true; abortTimer = setTimeout(() => socket.close(1011, 'synthetic abort'), 250);
      }
    } catch { peerFailures++; socket.close(1002); }
  });
});
try {
  http.listen(0, HOST);
  await once(http, 'listening');
  const result = await runDirectObserveSmoke({ proxyPort: http.address().port, authorized: true });
  assert.equal(peerFailures, 0);
  assert.equal(rejectedUpgrades, 0);
  assert.equal(authorizedUpgrades, 1);
  assert.equal(connections, 1);
  assert.equal(result.ok, false);
  assert.equal(result.stage, 'first-five-minute-observation');
  assert.deepEqual(result.observations, []);
  assert.ok(intendedWall && premature && sawAbortClose);
  const attempt = result.incompleteAttempt;
  assert.equal(attempt.number, 1);
  assert.equal(attempt.milestones.playHeartbeats, 2);
  assert.ok(attempt.milestones.displacementReports >= 2 && attempt.milestones.horizontalCollisions > 0);
  assert.ok(attempt.elapsedSincePixelsMs > 0 && attempt.elapsedSincePixelsMs < 30_000);
  console.log('Synthetic Direct close 1011 rejected after trusted movement, wall contact, and two signed heartbeats; no reconnect.');
} finally {
  clearTimeout(abortTimer);
  for (const socket of relay.clients) socket.terminate();
  await new Promise(resolve => relay.close(resolve));
  if (http.listening) {
    http.closeAllConnections();
    await new Promise(resolve => http.close(resolve));
  }
  clearTimeout(watchdog);
}
