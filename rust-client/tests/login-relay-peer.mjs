// Independent wire peer for a synthetic protocol-776 exchange; not Eaglercraft or a server.
import assert from 'node:assert/strict';
import { deflateSync, inflateSync } from 'node:zlib';
import { fixtureChunk, fixtureRegistries, terrainSpawn, terrainYaw } from './network-terrain-peer.mjs';

export const loginUsername = 'RadioFixture';
const protocol776 = Buffer.from([0x88, 0x06]);
const fixtureLimit = 4096;
const sessionUuid = Buffer.alloc(16, 0x42);
const keepAlive = Buffer.alloc(9);
keepAlive[0] = 4;
keepAlive.writeBigInt64BE(-0x1234567890abcdefn, 1);
const ping = Buffer.alloc(5);
ping[0] = 5;
ping.writeInt32BE(-2147483611, 1);

function varint(value) {
  assert.ok(Number.isSafeInteger(value) && value >= 0);
  const bytes = [];
  do {
    bytes.push((value & 127) | (value > 127 ? 128 : 0));
    value >>>= 7;
  } while (value);
  return Buffer.from(bytes);
}

function readLength(data, cap) {
  let length = 0;
  for (let i = 0; i < 3; i++) {
    if (i === data.length) return null;
    const byte = data[i];
    length |= (byte & 127) << (7 * i);
    if (!(byte & 128)) {
      assert.ok(length <= cap, 'fixture length limit');
      return [length, i + 1];
    }
  }
  assert.fail('more than 3 VarInt length bytes');
}

function string(value) {
  const bytes = Buffer.from(value);
  return Buffer.concat([varint(bytes.length), bytes]);
}

function outer(body) {
  return Buffer.concat([varint(body.length), body]);
}

function packet(body, threshold) {
  if (threshold === null) return outer(body);
  return outer(body.length < threshold
    ? Buffer.concat([Buffer.from([0]), body])
    : Buffer.concat([varint(body.length), deflateSync(body)]));
}

function packetBody(frame, threshold) {
  if (threshold === null) return frame;
  const field = readLength(frame, fixtureLimit);
  assert.ok(field, 'missing compression length field');
  const [declared, prefix] = field;
  const data = frame.subarray(prefix);
  if (declared === 0) {
    assert.ok(data.length > 0 && data.length < threshold, 'illegal uncompressed packet');
    return data;
  }
  assert.ok(declared >= threshold, 'compressed packet below threshold');
  const inflated = inflateSync(data, { maxOutputLength: declared, info: true });
  assert.equal(inflated.buffer.length, declared, 'zlib result must match declared length');
  assert.equal(inflated.engine.bytesWritten, data.length, 'compressed frame cannot contain extra bytes');
  return inflated.buffer;
}

function handshake(port, host) {
  const portBytes = Buffer.alloc(2);
  portBytes.writeUInt16BE(port);
  return Buffer.concat([Buffer.from([0]), protocol776, string(host), portBytes, Buffer.from([2])]);
}

function loginFinished(profileUuid, wideFrame) {
  const properties = wideFrame
    ? Buffer.concat([Buffer.from([1]), string('fixture'), string('x'.repeat(160)), Buffer.from([0])])
    : Buffer.from([0]);
  return Buffer.concat([Buffer.from([2]), profileUuid, string(loginUsername), properties, sessionUuid]);
}

const knownPacks = Buffer.concat([
  Buffer.from([0x0e, 1]), string('minecraft'), string('core'), string('26.2'),
]);

// Synthetic dimension fields needed by the Rust chunk-indexing path.
const registryPrefix = Buffer.concat([
  Buffer.from([0x07]), string('minecraft:dimension_type'), Buffer.from([1]), string('minecraft:overworld'),
]);
function nbtField(tag, name, payload) {
  const nameBytes = Buffer.from(name);
  return Buffer.concat([Buffer.from([tag, 0, nameBytes.length]), nameBytes, Buffer.from(payload)]);
}
const registry = Buffer.concat([
  registryPrefix, Buffer.from([1, 0x0a]),
  nbtField(3, 'min_y', [0xff, 0xff, 0xff, 0xc0]),
  nbtField(3, 'height', [0, 0, 1, 128]),
  nbtField(1, 'has_skylight', [1]), Buffer.from([0]),
]);
const enabled = Buffer.concat([Buffer.from([0x0c, 1]), string('minecraft:vanilla')]);
// Optional remote metadata, never a navigation target. Verify both actual
// Configuration and Play IDs without creating any new acknowledgement steps.
const ignoredLink = Buffer.concat([Buffer.from([1, 1, 6]), string('https://radio.invalid')]);
const configLinks = Buffer.concat([Buffer.from([0x10]), ignoredLink]);
const playLinks = Buffer.concat([Buffer.from([0x89, 0x01]), ignoredLink]);

const modes = {
  '/compression-zero': { threshold: 0, terminal: false },
  '/compression-mixed': { threshold: 8, terminal: false },
  '/uncompressed': { threshold: null, terminal: false },
  '/invalid-registry': { threshold: 8, terminal: false },
  '/trailing-zlib': { threshold: 0, terminal: true },
  '/encryption': { threshold: null, terminal: true },
};

export const loginModes = Object.freeze(Object.keys(modes));

export function expectedTrace(mode, spawn = false) {
  assert.ok(Object.hasOwn(modes, mode));
  const open = ['handshake-776-login', 'login-start'];
  if (modes[mode].terminal) return open;
  const config = [...open, 'login-ack', 'client-info', 'empty-known-packs', 'keep-alive', 'pong'];
  if (mode === '/invalid-registry') return config;
  config.push('configuration-finish-ack');
  if (spawn) config.push('play-teleport-ack', 'play-spawn-position');
  return config;
}

export function createLoginPeer(mode, port, send, host = '127.0.0.1', spawn = false, terrain = false, live = false, beforeTerrain, dimension, onPlayerLoaded) {
  assert.ok(Object.hasOwn(modes, mode));
  const options = modes[mode];
  const trace = [];
  let threshold = null;
  let pending = Buffer.alloc(0);
  const keepAlivePlay = Buffer.alloc(9);
  keepAlivePlay[0] = 0x2c;
  keepAlivePlay.writeBigInt64BE(-0x4312ab1098765432n, 1);
  const movement = [];
  let playPongs = 0;
  let chunkAcks = 0;
  let playerLoadedAcks = 0;
  let gapOpened = false;
  let swung = 0;
  let entityAttacks = 0;
  let entitySwings = 0;
  let entitySwingPending = false;
  const entityId = 42;
  function spawnEntity() {
    const coords = Buffer.alloc(24);
    [8, 1, 10].forEach((value, index) => coords.writeDoubleBE(value, index * 8));
    const body = Buffer.concat([Buffer.from([1, entityId]), Buffer.alloc(16, 0x44), varint(156),
      coords, Buffer.from([0, 0, 0, 0, 0])]); // zero velocity, three angles, data
    send(Buffer.concat([packet(Buffer.from([0]), threshold), packet(body, threshold)]));
  }
  function moveEntity(delta) {
    const data = Buffer.alloc(9);
    data.set([0x35, entityId], 0);
    data.writeInt16BE(delta, 2);
    data[8] = 1;
    send(packet(data, threshold));
  }
  let packDeclines = 0;
  let playTokenPongs = 0;
  const selections = [];
  const packId = Buffer.alloc(16, 0x19);
  const playPing = Buffer.from([0x3d, 0xff, 0x80, 0x12, 0x34]);
  function stats() {
    const health = Buffer.alloc(10);
    health[0] = 0x68;
    health.writeFloatBE(17.5, 1);
    health[5] = 18;
    health.writeFloatBE(5, 6);
    const xp = Buffer.alloc(7);
    xp[0] = 0x67;
    xp.writeFloatBE(0.4, 1);
    xp.set([7, 30], 5);
    return [health, xp];
  }
  function stoneSound() {
    const payload = Buffer.alloc(29);
    payload[0] = 4; // blocks source
    payload.writeInt32BE(64, 1);
    payload.writeInt32BE(16, 5);
    payload.writeInt32BE(88, 9);
    payload.writeFloatBE(1, 13);
    payload.writeFloatBE(1, 17);
    send(packet(Buffer.concat([Buffer.from([0x75]), varint(1597), payload]), threshold));
  }
  function hotbar() {
    const items = Array.from({ length: 46 }, (_, i) =>
      i === 36 ? Buffer.from([2, 1, 0, 0]) :
      i === 37 ? Buffer.from([3, 9, 0, 0]) : Buffer.from([0]));
    return Buffer.concat([Buffer.from([0x12, 0, 1, items.length]), ...items, Buffer.from([0])]);
  }
  function ambient(level) {
    const withBlockSection = Buffer.from([1, 0, 0, 0, 0, 0, 0, 0, 2]);
    const body = Buffer.concat([Buffer.from([0x30, 0, 0, 0]), withBlockSection,
      Buffer.from([0, 0, 0, 1]), varint(2048), Buffer.alloc(2048, level * 17)]);
    send(packet(body, threshold));
  }
  const actions = [];

  const blockPos = (x, y, z) => {
    const packed = ((BigInt(x) & 0x3ffffffn) << 38n) |
      ((BigInt(z) & 0x3ffffffn) << 12n) | (BigInt(y) & 0xfffn);
    const field = Buffer.alloc(8);
    field.writeBigUInt64BE(packed);
    return field;
  };
  function openGap(sequence) {
    const center = Buffer.concat([Buffer.from([8]), blockPos(8, 2, 7), Buffer.from([0])]);
    const neighbors = [];
    for (let x of [7, 8]) {
      for (let y of [1, 2, 3]) {
        if (x !== 8 || y !== 2) neighbors.push(varint((x << 8) | (7 << 4) | y));
      }
    }
    const section = Buffer.concat([Buffer.from([0x54]), Buffer.alloc(8), varint(neighbors.length), ...neighbors]);
    gapOpened = true;
    send(Buffer.concat([packet(center, threshold), packet(section, threshold), packet(Buffer.from([4, sequence]), threshold)]));
  }


  function sendChunk() {
    const chunk = packet(fixtureChunk(dimension), threshold);
    if (live) send(packet(Buffer.from([0x0c]), threshold));
    send(chunk.subarray(0, 13));
    send(chunk.subarray(13));
    if (live) send(packet(Buffer.from([0x0b, 1]), threshold));
  }

  function handle(body) {
    if (live && trace.at(-1) === 'client-info' && body[0] === 0x06) {
      assert.deepEqual(body, Buffer.concat([Buffer.from([6]), packId, Buffer.from([1])]));
      ++packDeclines;
      return;
    }
    if (live && trace.at(-1) === 'play-spawn-position') {
      if (body[0] === 0x2c) {
        assert.deepEqual(body, Buffer.from([0x2c]), 'Player Loaded has an empty Java payload');
        assert.equal(++playerLoadedAcks, 1, 'one Player Loaded per synthetic join');
        onPlayerLoaded?.();
        return;
      }
      if (body[0] === 0x01) {
        assert.deepEqual(body, Buffer.from([1, entityId]), 'entity attack uses split 26.2 opcode');
        ++entityAttacks;
        entitySwingPending = true;
        send(packet(Buffer.from([0x4d, 1, entityId]), threshold));
        return;
      }
      if (body[0] === 0x35) {
        assert.deepEqual(body, Buffer.from([0x35, 0, 1]));
        selections.push(1);
        send(Buffer.concat([
          packet(Buffer.from([0x69, 1]), threshold),
          packet(Buffer.from([0x14, 0, 2, 0, 37, 2, 9, 0, 0]), threshold),
        ]));
        return;
      }
      if (body[0] === 0x2d) {
        assert.deepEqual(body.subarray(1), playPing.subarray(1));
        ++playTokenPongs;
        return;
      }
      if (body[0] === 0x0b) {
        assert.equal(body.length, 5);
        assert.equal(body.readFloatBE(1), 4);
        ++chunkAcks;
        return;
      }
      if (body[0] === 0x29) {
        assert.equal(body.length, 12);
        assert.equal(body[1], 0, 'start the creative fixture break');
        assert.deepEqual(body.subarray(2, 10), blockPos(8, 2, 7));
        assert.equal(body[10], 3, 'hit south side of the stone wall');
        assert.equal(body[11], 1);
        actions.push('break');
        openGap(1);
        return;
      }
      if (body[0] === 0x3f) {
        assert.deepEqual(body, Buffer.from([0x3f, 0]));
        if (entitySwingPending) {
          entitySwingPending = false;
          ++entitySwings;
        } else {
          ++swung;
        }
        return;
      }
      if (body[0] === 0x1c) {
        assert.deepEqual(body.subarray(1), keepAlivePlay.subarray(1));
        ++playPongs;
        return;
      }
      assert.equal(body[0], 0x1f, 'interactive movement is a position+rotation packet');
      assert.equal(body.length, 34);
      const [x, y, z] = [1, 9, 17].map(i => body.readDoubleBE(i));
      assert.ok(Math.abs(x - 8) < 0.01 && Math.abs(y - 1) < 0.001 && z >= (gapOpened ? 4 : 8.29) && z < 12.01,
        'reported position must track the player without crossing the wall');
      movement.push({ x, y, z, collided: Boolean(body[33] & 2) });
      return;
    }
    switch (trace.length) {
      case 0:
        assert.deepEqual(body, handshake(port, host), 'handshake enters login on protocol 776');
        trace.push('handshake-776-login');
        break;
      case 1: {
        const prefix = Buffer.concat([Buffer.from([0]), string(loginUsername)]);
        assert.equal(body.length, prefix.length + 16, 'Login Start includes 16-byte profile ID');
        assert.deepEqual(body.subarray(0, prefix.length), prefix);
        trace.push('login-start');
        if (mode === '/encryption') {
          // Empty server ID, two-byte dummy key, one-byte challenge, requires authentication.
          send(outer(Buffer.from([1, 0, 2, 0xaa, 0xbb, 1, 0xcc, 1])));
          break;
        }
        const finished = loginFinished(body.subarray(prefix.length), options.threshold === null);
        threshold = options.threshold;
        if (mode === '/trailing-zlib') {
          send(Buffer.concat([
            outer(Buffer.from([3, 0])),
            outer(Buffer.concat([varint(finished.length), deflateSync(finished), Buffer.from([0])])),
          ]));
          break;
        }
        const response = packet(finished, threshold);
        if (threshold === null) {
          assert.ok(response[0] & 128, 'exercise a split multi-byte length');
          send(response.subarray(0, 1));
          send(response.subarray(1, 16));
          send(response.subarray(16));
        } else {
          // Put a complete Set Compression and a partial compressed login packet into
          // one WebSocket message. Mode must change before processing that packet.
          send(Buffer.concat([outer(Buffer.from([3, threshold])), response.subarray(0, 7)]));
          send(response.subarray(7));
        }
        break;
      }
      case 2:
        assert.ok(!options.terminal, 'must not acknowledge failed login');
        assert.deepEqual(body, Buffer.from([3]), 'Login Acknowledgement');
        trace.push('login-ack');
        break;
      case 3:
        assert.deepEqual(body, Buffer.from('0005656e5f75730800017f01000000', 'hex'), 'client preferences');
        trace.push('client-info');
        if (live) {
          const offer = Buffer.concat([Buffer.from([9]), packId, string('https://radio-fixture.invalid/test.zip'), Buffer.from([0, 0, 0])]);
          send(packet(offer, threshold));
        }
        // Three distinct configuration packets, coalesced over two WebSocket messages.
        // At threshold 8, the known packs and Keep Alive compress, but Ping does not.
        {
          const batch = Buffer.concat([packet(knownPacks, threshold), packet(keepAlive, threshold), packet(ping, threshold)]);
          send(batch.subarray(0, batch.length - 2));
          send(batch.subarray(batch.length - 2));
        }
        break;
      case 4:
        assert.deepEqual(body, Buffer.from([7, 0]), 'client cannot claim cached packs');
        trace.push('empty-known-packs');
        break;
      case 5:
        assert.deepEqual(body, keepAlive, 'Keep Alive echoes signed 64-bit value');
        trace.push('keep-alive');
        break;
      case 6:
        assert.deepEqual(body, ping, 'Pong echoes signed 32-bit value');
        trace.push('pong');
        if (mode === '/invalid-registry') {
          const invalid = Buffer.concat([registryPrefix, Buffer.from([2])]);
          send(Buffer.concat([packet(invalid, threshold), packet(Buffer.from([3]), threshold)]));
        } else {
          const registries = terrain ? fixtureRegistries(dimension) : [registry];
          send(Buffer.concat([...registries, enabled, configLinks, Buffer.from([3])].map(body => packet(body, threshold))));
        }
        break;
      case 7:
        assert.notEqual(mode, '/invalid-registry', 'must not finish after malformed registry data');
        assert.deepEqual(body, Buffer.from([3]), 'Configuration Finish Acknowledgement');
        trace.push('configuration-finish-ack');
        if (spawn) {
          const level = string('minecraft:overworld');
          const login = Buffer.concat([
            Buffer.from([0x31, 0, 0, 0, 23, 0, 1]), level,
            Buffer.from([20, 8, 6, 0, 1, 0, 0]), level,
            Buffer.from([0, 0, 0, 0, 0, 0, 0, 42, 1, 0xff, 0, 1, 0, 0, 63, 0, 0]),
          ]);
          const position = Buffer.alloc(63);
          position.set([0x48, 0xac, 2]);
          const spawnPos = terrain ? terrainSpawn : [2, 72, -3];
          spawnPos.forEach((v, i) => position.writeDoubleBE(v, 3 + 8 * i));
          position.writeFloatBE(terrain ? terrainYaw : 90, 51);
          const messages = terrain ? [login, playLinks, position] : [login, position];
          const batch = Buffer.concat(messages.map(body => packet(body, threshold)));
          send(batch.subarray(0, 11));
          send(batch.subarray(11));
        }
        break;
      case 8:
        assert.ok(spawn, 'unexpected packet after leaving configuration');
        assert.deepEqual(body, Buffer.from([0, 0xac, 2]), 'server teleport 300 acknowledged');
        trace.push('play-teleport-ack');
        break;
      case 9:
        assert.ok(spawn && body.length === 34 && body[0] === 0x1f && body[33] === 0, 'initial Play position/rotation echo');
        const expectedPosition = terrain ? terrainSpawn : [2, 72, -3];
        assert.deepEqual([1, 9, 17].map(offset => body.readDoubleBE(offset)), expectedPosition);
        assert.equal(body.readFloatBE(25), terrain ? terrainYaw : 90);
        trace.push('play-spawn-position');
        if (live) send(Buffer.concat([
          packet(Buffer.from([0x0a, 2, 0]), threshold),
          packet(Buffer.from([0x26, 13, 0, 0, 0, 0]), threshold),
          packet(Buffer.from([0x5e, 0, 0]), threshold),
          packet(Buffer.from([0x5f, 8]), threshold),
        ]));
        if (terrain) {
          if (beforeTerrain) beforeTerrain(body => send(packet(body, threshold)), sendChunk);
          else sendChunk();
        }
        if (live) send(Buffer.concat([packet(keepAlivePlay, threshold), packet(playPing, threshold),
          packet(hotbar(), threshold), packet(Buffer.from([0x69, 0]), threshold), ...stats().map(body => packet(body, threshold))]));
        break;
      default:
        assert.fail('unexpected packet after leaving configuration');
    }
  }

  return {
    trace,
    movement,
    actions,
    get chunkAcks() { return chunkAcks; },
    get playerLoadedAcks() { return playerLoadedAcks; },
    get swung() { return swung; },
    get entityAttacks() { return entityAttacks; },
    get entitySwings() { return entitySwings; },
    spawnEntity,
    moveEntity,
    closeBundle() { send(packet(Buffer.from([0]), threshold)); },
    stoneSound,
    get packDeclines() { return packDeclines; },
    get playTokenPongs() { return playTokenPongs; },
    selections,
    ambient,
    get playPongs() { return playPongs; },
    forget() { send(packet(Buffer.concat([Buffer.from([0x25]), Buffer.alloc(8)]), threshold)); },
    resend() { sendChunk(); },
    receive(chunk, binary) {
      assert.ok(binary, 'only binary messages are accepted');
      assert.ok(pending.length + chunk.length <= fixtureLimit, 'fixture input cap');
      pending = Buffer.concat([pending, chunk]);
      while (pending.length) {
        const length = readLength(pending, fixtureLimit);
        if (!length) break;
        const [size, prefix] = length;
        assert.ok(size, 'empty packet');
        const end = prefix + size;
        if (end > pending.length) break;
        const frame = pending.subarray(prefix, end);
        pending = pending.subarray(end);
        handle(packetBody(frame, threshold));
      }
    },
  };
}
