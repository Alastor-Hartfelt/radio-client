// Direct EaglerX v5 / Java 776 loopback peer used by the Android-emulated
// touch harness. This receives network reports; it does not simulate a device.
import assert from 'node:assert/strict';
import { pathToFileURL } from 'node:url';
import { createDirectInteractivePeer, directInteractiveUsername } from './direct-interactive-peer.mjs';
import { createJumpTerrainPeer } from './jump-terrain-peer.mjs';
import { terrainSpawn } from './network-terrain-peer.mjs';

export const touchTerrainUsername = directInteractiveUsername;
export const touchForwardPath = '/touch-forward';
export const touchJumpPath = '/touch-jump';

const minWalk = 0.15;
const wallFront = 8.29;
const nearWall = 8.68;
const openStop = 8.95;
const positionEpsilon = 0.006;
const maxInFlight = 0.60;
const sampleCap = 512;

export function createTouchTerrainPeer({ send, scenario = 'forward' }) {
  if (scenario === 'jump') return createJumpTerrainPeer({ send });
  assert.equal(scenario, 'forward', 'unknown touch fixture scenario');

  const forward = [];
  const postRelease = [];
  const [spawnX, spawnY, spawnZ] = terrainSpawn;
  let state = 'idle';
  let lastZ = spawnZ;
  let originZ = spawnZ;
  let needsOpenPath = true;
  let releaseZ = spawnZ;
  let releaseBudget = 1;
  let terminalReleasePose = false;
  let collided = false;
  let idleReports = 0;
  let wireReports = 0;

  const peer = createDirectInteractivePeer({
    send,
    validateMovement(sample) {
      const { x, y, z, collided: hitsWall, onGround } = sample;
      assert.ok(Math.abs(x - spawnX) < 0.01 && Math.abs(y - spawnY) < 0.0125 &&
        z >= wallFront && z < spawnZ + 0.01, 'touch-forward signed pose crossed the wall or left the lane');
      assert.ok(!hitsWall || z <= nearWall, 'horizontal collision reported before arriving at the wall');

      if (state === 'idle') {
        assert.ok(idleReports === 0 && Math.abs(z - spawnZ) <= positionEpsilon,
          'movement or duplicate report before touch press');
        ++idleReports;
      } else if (state === 'holding') {
        assert.ok(onGround, 'on-ground flag lost during level touch-forward movement');
        assert.ok(z <= lastZ + positionEpsilon, 'forward hold cannot send retrograde Z');
        const distinct = Math.abs(z - lastZ) > positionEpsilon;
        assert.ok(distinct || hitsWall, 'duplicate movement while forward remains unobstructed');
        if (distinct || !collided) {
          if (forward.length === sampleCap) forward.shift();
          forward.push(sample);
        }
        collided ||= hitsWall;
      } else if (state === 'released') {
        assert.ok(postRelease.length < releaseBudget && !terminalReleasePose && onGround &&
          z <= lastZ + positionEpsilon && releaseZ - z <= maxInFlight,
        'continued or duplicate movement after touch release');
        terminalReleasePose = Math.abs(z - lastZ) <= positionEpsilon;
        assert.ok(!needsOpenPath || z > nearWall, 'release probe reached the wall before it could test stopping');
        postRelease.push(sample);
      } else {
        assert.fail('unexpected movement or duplicate after confirmed touch release');
      }
      lastZ = z;
      ++wireReports;
      return true;
    },
  });

  return Object.defineProperties(Object.assign(peer, {
    beginForward() {
      assert.ok(peer.complete && peer.chunkAcks >= 1 && !peer.closed && (state === 'idle' || state === 'stopped'),
        'arm touch-forward only after the fixture column is acknowledged and any prior hold is stopped');
      originZ = lastZ;
      forward.length = 0;
      postRelease.length = 0;
      collided = false;
      state = 'holding';
    },
    // Call at touch release; one already queued WebSocket sample may arrive
    // afterward. The harness must observe a short quiet window before confirming.
    releaseForward({ requireOpenPath = true, allowOneHeldPoseBeforeRelease = false } = {}) {
      assert.ok(state === 'holding' && originZ - lastZ >= minWalk, 'release requires observed forward progress');
      assert.ok(!requireOpenPath || (!collided && lastZ >= openStop),
        'release must be tested before the wall can stop the client');
      needsOpenPath = requireOpenPath;
      releaseZ = lastZ;
      releaseBudget = allowOneHeldPoseBeforeRelease ? 2 : 1;
      terminalReleasePose = false;
      state = 'released';
    },
    confirmStopped() {
      assert.equal(state, 'released', 'observe a quiet interval after touch release');
      state = 'stopped';
    },
  }), {
    touchState: { enumerable: true, get: () => state },
    forwardSamples: { enumerable: true, get: () => forward.map(sample => ({ ...sample })) },
    postReleaseSamples: { enumerable: true, get: () => postRelease.map(sample => ({ ...sample })) },
    z: { enumerable: true, get: () => lastZ },
    distance: { enumerable: true, get: () => originZ - lastZ },
    collided: { enumerable: true, get: () => collided },
    wireReports: { enumerable: true, get: () => wireReports },
  });
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { test } = await import('node:test');
  const open = [
    '0102000100050001030805526164696f04746573740005526164696f',
    '0405526164696f000000000000', '08', '0005656e5f75730800017f01000000',
    '0700', '0580000025', '03', '00ac02',
    '1f40200000000000003ff00000000000004028000000000000433400000000000000',
  ].map(hex => Buffer.from(hex, 'hex'));

  function start(scenario) {
    const sent = [];
    const peer = createTouchTerrainPeer({ send: message => sent.push(message), scenario });
    for (const body of open) peer.receive(body, true);
    peer.receive(Buffer.from([0x0b, 0x40, 0x80, 0, 0]), true);
    const heartbeat = sent.at(-1);
    assert.equal(heartbeat[0], 0x2c);
    assert.ok(heartbeat.readBigInt64BE(1) < 0);
    peer.receive(Buffer.concat([Buffer.from([0x1c]), heartbeat.subarray(1)]), true);
    return peer;
  }

  function movement(z, flags = 1, y = 1, x = 8) {
    const packet = Buffer.alloc(34);
    packet[0] = 0x1f;
    packet.writeDoubleBE(x, 1);
    packet.writeDoubleBE(y, 9);
    packet.writeDoubleBE(z, 17);
    packet.writeFloatBE(180, 25);
    packet[33] = flags;
    return packet;
  }

  test('touch-forward advances on ground, then releases in open terrain without residual motion', () => {
    const peer = start();
    peer.receive(movement(12), true);
    assert.throws(() => peer.receive(movement(12), true), /duplicate report before touch press/);
    peer.beginForward();
    for (const z of [11.65, 11.22, 10.81]) peer.receive(movement(z), true);
    assert.equal(peer.touchState, 'holding');
    assert.ok(peer.distance > 1);
    assert.deepEqual(peer.forwardSamples.map(report => [report.z, report.onGround]),
      [[11.65, true], [11.22, true], [10.81, true]]);
    assert.throws(() => peer.receive(movement(10.81), true), /duplicate movement/);
    peer.releaseForward();
    assert.equal(peer.touchState, 'released');
    peer.receive(movement(10.72), true); // Single bounded in-flight report.
    assert.throws(() => peer.receive(movement(10.63), true), /after touch release/);
    const reports = peer.wireReports;
    peer.confirmStopped();
    assert.equal(peer.touchState, 'stopped');
    assert.equal(peer.z, 10.72);
    assert.deepEqual(peer.postReleaseSamples.map(report => report.z), [10.72]);
    assert.throws(() => peer.receive(movement(10.72), true), /duplicate after confirmed/);
    assert.equal(peer.wireReports, reports);
    peer.observeClose(1000);
  });

  test('the reconnect dispatch window admits one in-flight hold plus terminal pose, within a total budget', () => {
    const peer = start();
    peer.beginForward();
    peer.receive(movement(11.65), true);
    peer.releaseForward({ allowOneHeldPoseBeforeRelease: true });
    peer.receive(movement(11.27), true);
    assert.throws(() => peer.receive(movement(10.98), true), /after touch release/);
    peer.receive(movement(11.27), true); // Forced final report for the same physical pose.
    assert.throws(() => peer.receive(movement(11.27), true), /after touch release/);
    peer.confirmStopped();
    assert.throws(() => peer.receive(movement(11.26), true), /duplicate after confirmed/);
  });

  test('touch-forward wall contact stays in bounds and does not hide the separate release requirement', () => {
    const peer = start();
    peer.beginForward();
    assert.throws(() => peer.receive(movement(11, 0), true), /on-ground flag/);
    assert.throws(() => peer.receive(movement(11, 3), true), /before arriving at the wall/);
    assert.throws(() => peer.receive(movement(10, 1, 1, -8), true), /signed pose/);
    peer.receive(movement(10), true);
    assert.throws(() => peer.receive(movement(11), true), /retrograde Z/);
    peer.receive(movement(8.47, 3), true);
    assert.equal(peer.collided, true);
    peer.receive(movement(8.47, 3), true); // Blocked repeat is not a second displacement.
    assert.equal(peer.forwardSamples.length, 2);
    assert.throws(() => peer.receive(movement(7.9, 3), true), /crossed the wall/);
    assert.throws(() => peer.releaseForward(), /before the wall/);
    peer.releaseForward({ requireOpenPath: false });
    peer.confirmStopped();
    assert.equal(peer.z, 8.47);
  });

  test('touch-jump uses the separate stationary network rise and grounded landing peer', () => {
    const peer = start('jump');
    peer.beginJump();
    for (const [y, flags] of [[1.2, 0], [2, 0], [1.4, 0], [1, 1]]) {
      peer.receive(movement(12, flags, y), true);
    }
    assert.equal(peer.jumpState, 'landed');
    assert.equal(peer.peakY, 2);
    assert.deepEqual(peer.jumpOrder, { riseAt: 0, descentAt: 2, landingAt: 3 });
    assert.throws(() => peer.receive(movement(12, 0, 1.2), true), /without a newly armed/);
    peer.observeClose(1000);
  });
}
