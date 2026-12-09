// Synthetic Java 26.2 fixture; no game dependency or external backend.
import assert from 'node:assert/strict';
import { createServer } from 'node:net';
import { deflateSync, inflateSync } from 'node:zlib';
import { createLoginPeer, expectedTrace } from './login-relay-peer.mjs';
import { runCreativeBreakSmoke } from './local-wisp-creative-break-smoke.mjs';

const host = '127.0.0.1', mode = '/compression-mixed', limit = 8192;
const wait = expectedTrace(mode).length;
const target = Buffer.from('0000020000008001', 'hex');
const exact = Buffer.concat([Buffer.from([0x29, 0]), target, Buffer.from([3, 1])]);
const air = Buffer.concat([Buffer.from([8]), target, Buffer.from([0])]);
function vint(n) { const a=[]; do { a.push((n&127)|(n>=128?128:0)); n>>>=7; } while(n); return Buffer.from(a); }
function parse(bytes) {
  let value = 0;
  for (let i = 0; i < bytes.length && i < 3; ++i) {
    value |= (bytes[i] & 127) << (7 * i);
    if (!(bytes[i] & 128)) return [value, i + 1];
  }
  assert.ok(bytes.length < 3, 'fixture VarInt size cap');
  return null;
}
function frame(body) { const b=body.length<8?Buffer.concat([Buffer.from([0]),body]):Buffer.concat([vint(body.length),deflateSync(body)]);return Buffer.concat([vint(b.length),b]); }
function column() {
  const b = Buffer.alloc(2048);
  for (let z=0;z<16;z++) b.writeBigUInt64BE(0x1111111111111111n, z*8);
  for (let x=5;x<=10;x++) {
    for (let y=1;y<=2;y++) {
      if (x===8 && y===2) continue;
      const at=(y*16+8)*8;
      b.writeBigUInt64BE(b.readBigUInt64BE(at)|(2n<<BigInt(x*4)),at);
    }
  }
  const c=Buffer.alloc(4);c.writeUInt16BE(267);
  const s=Buffer.concat([c,Buffer.from([4,3,0,9,1]),b,Buffer.alloc(2)]);
  return Buffer.concat([Buffer.from([0x2d]),Buffer.alloc(9),vint(s.length),s,Buffer.alloc(7)]);
}
const level=Buffer.concat([Buffer.from([19]),Buffer.from('minecraft:overworld')]);
const login=Buffer.concat([Buffer.from([0x31,0,0,0,23,0,1]),level,
  Buffer.from([20,8,6,0,1,0,0]),level,Buffer.from([0,0,0,0,0,0,0,42,1,0xff,0,1,0,0,63,0,0])]);
const pos=Buffer.alloc(63);
pos.set([0x48,0xac,2]); [8.5,1,12.5].forEach((n,i)=>pos.writeDoubleBE(n,3+8*i));
pos.writeFloatBE(180,51);pos.writeFloatBE(22,55);
let socket, airTimer, started = 0, swings = 0;
const errors=[];
const tcp=createServer(candidate=>{
  if (socket || candidate.remoteAddress !== host) {
    errors.push('unexpected TCP connection');
    candidate.destroy();
    return;
  }
  socket = candidate;
  const send=(...packets)=>candidate.write(Buffer.concat(packets.map(frame)));
  const config=createLoginPeer(mode,25565,bytes=>candidate.write(bytes),'radio-fixture.invalid',false,true);
  let pending=Buffer.alloc(0), setup=false, anchor=false;
  candidate.on('error',e=>errors.push(e.message));
  candidate.on('data',data=>{
    try {
      if (!setup) {
        config.receive(data,true);
        if (config.trace.length===wait) {
          setup=true;send(login,pos,Buffer.from([0x0c]),column(),Buffer.from([0x0b,1]));
        }
        return;
      }
      assert.ok(pending.length + data.length <= limit);
      pending = Buffer.concat([pending, data]);
      while (pending.length) {
        const info = parse(pending);
        if (!info) break;
        assert.ok(info[0] > 0 && info[0] <= limit);
        if (pending.length < info[0] + info[1]) break;
        const b=pending.subarray(info[1],info[0]+info[1]);pending=pending.subarray(info[0]+info[1]);
        const [size, head] = parse(b) ?? [];
        assert.ok(head && size <= limit);
        const encoded = b.subarray(head);
        const body = size ? inflateSync(encoded, { maxOutputLength: size }) : encoded;
        assert.ok(size ? body.length === size && size >= 8 : body.length > 0 && body.length < 8);
        if (body[0]===0) {
          assert.deepEqual(body,Buffer.from([0,0xac,2]));anchor=true;
        } else if (body[0]===0x1f) {
          assert.ok(anchor && body.length===34);
        } else if (body[0]===0x0b) {
          assert.deepEqual(body,Buffer.from([0x0b,0x40,0x80,0,0]));
        } else if (body[0]===0x29) {
          assert.deepEqual(body,exact);assert.equal(++started,1);
          send(Buffer.from([4,1]));
        } else if (body[0]===0x3f) {
          assert.deepEqual(body,Buffer.from([0x3f,0]));assert.equal(started,1);assert.equal(++swings,1);
          airTimer = setTimeout(()=>{if(!candidate.destroyed)send(air);},175);
        } else throw new Error('unexpected synthetic client write '+body[0]);
      }
    } catch(e) {errors.push(e.message);candidate.destroy();}
  });
});
try {
  await new Promise((resolve,reject)=>{tcp.once('error',reject);tcp.listen(0,host,resolve);});
  const result=await runCreativeBreakSmoke({backendPort:tcp.address().port,authorized:true});
  assert.ok(result.ok, JSON.stringify(result));
  assert.deepEqual(errors, []);
  assert.deepEqual([started, swings], [1, 1]);
  console.log('Wisp Creative synthetic fixture: exact action, separate ACK and AIR, fresh passage and teardown.');
} finally {
  clearTimeout(airTimer);
  socket?.destroy();
  await new Promise(resolve => tcp.close(resolve));
}
