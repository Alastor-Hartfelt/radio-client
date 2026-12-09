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
        assert.ok(postRelease.length === 0 && onGround && z <= lastZ + positionEpsilon &&
          lastZ - z <= maxInFlight, 'continued or duplicate movement after touch release');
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
    releaseForward({ requireOpenPath = true } = {}) {
      assert.ok(state === 'holding' && originZ - lastZ >= minWalk, 'release requires observed forward progress');
      assert.ok(!requireOpenPath || (!collided && lastZ >= openStop),
        'release must be tested before the wall can stop the client');
      needsOpenPath = requireOpenPath;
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
