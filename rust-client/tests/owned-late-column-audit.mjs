// Independent audit for one owned local Direct fixture. No frame payloads in reports.
import assert from 'node:assert/strict';
const name=Buffer.from('RadioFixture');
const HELLO=Buffer.concat([Buffer.from('0102000100050001030805526164696f047465737400','hex'),Buffer.from([name.length]),name]);
const LOGIN=Buffer.concat([Buffer.from([4,name.length]),name,Buffer.alloc(6)]);
const MAX_FRAMES=4096,MAX_TOTAL=16*1024*1024;
function close(a,b,eps=.004){return Number.isFinite(a)&&Math.abs(a-b)<=eps;}
function varint(bytes, start = 0) {
  let value = 0;
  for (let i = 0; i < 5 && i + start < bytes.length; ++i) {
    const b = bytes[i + start];
    assert.ok(i < 4 || b <= 15);
    value |= (b & 127) << (i * 7);
    if (!(b & 128)) return [value, i + start + 1];
  }
  throw new Error('truncated or excessive VarInt');
}

function readOwnedCellColumn(p,columnZ,redRaw){
  assert.equal(p[0],0x2d);
  assert.equal(p.readInt32BE(1),0);assert.equal(p.readInt32BE(5),columnZ);
  let at=9;
  function v(cap){
    const [n,next]=varint(p,at);
    assert.ok(n>=0&&n<=cap);at=next;return n;
  }
  const maps=v(6);
  for(let i=0;i<maps;++i){v(5); const words=v(256); at+=words*8;}
  const sectionBytes=v(2**20);
  const end=at+sectionBytes;
  assert.ok(end<p.length-6);
  function palette(size,min,max){
    assert.ok(at<end);
    const selector=p[at++];
    if(selector===0){const state=v(65535);return ()=>state;}
    assert.ok(selector<=max,'pinned tiny native palette must not use global mode');
    const width=Math.max(min,selector),values=[];
    const count=v(1<<width);
    assert.ok(count>0);
    for(let i=0;i<count;++i)values.push(v(65535));
    const base=at, perWord=Math.floor(64/width), valueMask=BigInt((1<<width)-1);
    at+=Math.ceil(size/perWord)*8;
    assert.ok(at<=end);
    return index=>{
      assert.ok(index>=0&&index<size);
      const word=p.readBigUInt64BE(base+Math.floor(index/perWord)*8);
      const value=values[Number((word>>BigInt((index%perWord)*width))&valueMask)];
      assert.ok(value!==undefined);
      return value;
    };
  }
  let proof;
  // Verified pinned Overworld minY=-64, 24 sections. The Y=0 section is index 4.
  for(let section=0;section<24;++section){
    assert.ok(at+4<=end);
    const count=p.readUInt16BE(at),fluid=p.readUInt16BE(at+2);at+=4;
    assert.ok(count<=4096&&fluid===0);
    const blocks=palette(4096,4,8);
    palette(64,1,3);
    if(section!==4)continue;
    const raw=(x,y,z)=>blocks((y*16+z)*16+x);
    proof={floor:[raw(8,0,2),raw(8,0,5),raw(8,0,14)],
      wall:[raw(8,1,3),raw(8,2,3)],entry:[raw(8,1,0),raw(8,2,0)]};
  }
  assert.equal(at,end);
  const expected=columnZ===3?redRaw:1;
  assert.deepEqual(proof,{floor:[expected,expected,expected],
    wall:columnZ===3?[redRaw,redRaw]:[0,0],entry:[0,0]},'native column palette, exact protected floor/wall and entry');
  return proof;
}
// Native WebSocket audit for one isolated session; report only typed fixture results.
export function lazyColumnWireAudit(redRaw) {
  assert.ok(Number.isInteger(redRaw)&&redRaw>1);
  let count = 0, bytes = 0;
  let phase = 'hello', selected = false, allowed = false, serverFinish = false;
  let configFinish = false, clientInfo = false, login = false, mayMove = false;
  let configToken, configPing, playPing, walking='before';
  const chunks=new Map(),resident=new Set(),poses=[]; let irrelevantForgets=0;
  const pending = [];
  const teleports = new Set();
  const inbound = new Set();
  const replied = new Set();
  const proof = { protocolSelected: false, loginFinished: false, configurationFinished: false,
    playLogin: false, exactTeleportEchoes: 0, columns: 0, ready: 0,
    movementReports: 0, displacementReports: 0, horizontalCollisions: 0, playHeartbeats: 0,
    lateArrivalZ:null,oldColumnForgetZ:null,resubscribeZ:null };
  const bounded = frame => {
    assert.ok(Buffer.isBuffer(frame) && frame.length > 0 && frame.length <= MAX_TOTAL &&
      ++count <= MAX_FRAMES && (bytes += frame.length) <= MAX_TOTAL);
  };
  const echo = (actual, expected) => { assert.ok(expected); assert.deepEqual(actual, expected); };
  let lastZ = 12.5;
  return {
    proof,
    get ready() {
      return proof.loginFinished && proof.configurationFinished && proof.playLogin &&
        proof.exactTeleportEchoes > 0 && proof.columns >= 3 && pending.length === 0;
    },
    chunks,poses,resident,
    allowWalking() {
      assert.ok(!mayMove&&this.ready&&proof.columns===3&&!chunks.has(3));
      mayMove=true;walking='forward';
    },
    allowReturn() { assert.ok(walking==='forward'&&proof.horizontalCollisions>0);walking='return'; },
    received(frame) {
      bounded(frame);
      if (phase === 'version') {
        assert.equal(frame[0], 2);
        assert.equal(frame.readUInt16BE(1), 5);
        assert.equal(frame.readUInt16BE(3), 776);
        assert.equal(selected, false);
        selected = proof.protocolSelected = true;
      } else if (phase === 'allow') {
        assert.equal(frame.length, 2 + name.length + 16 + 2);
        assert.equal(frame[0], 5);
        assert.equal(frame[1], name.length);
        assert.deepEqual(frame.subarray(2, 2 + name.length), name);
        assert.deepEqual(frame.subarray(-2), Buffer.alloc(2));
        assert.equal(allowed, false);
        allowed = true;
      } else if (phase === 'server-finish') {
        assert.deepEqual(frame, Buffer.from([9]));
        serverFinish = proof.loginFinished = true;
        phase = 'config';
      } else if (phase === 'config') {
        if (frame.equals(Buffer.from([3]))) configFinish = true;
        else if (frame[0] === 4 && frame.length === 9) configToken = Buffer.from(frame);
        else if (frame[0] === 5 && frame.length === 5) configPing = Buffer.from(frame);
      } else if (phase === 'play') {
        if (frame[0] === 0x31) {
          assert.equal(login, false);
          login = proof.playLogin = true;
        } else if (frame[0] === 0x48) {
          // A fresh session can have two initial same-anchor corrections.
          // No later server pose is accepted as measured local movement.
          assert.ok(login && !mayMove && pending.length < 2 && teleports.size < 2);
          const [id, at] = varint(frame, 1);
          assert.ok(id >= 0 && !teleports.has(id) && frame.length === at + 60);
          assert.equal(frame.readUInt32BE(at + 56) & 7, 0);
          const position = frame.subarray(at, at + 24);
          assert.ok(close(position.readDoubleBE(0), 8.5) && close(position.readDoubleBE(8), 1)
            && close(position.readDoubleBE(16), 12.5));
          teleports.add(id);
          pending.push({ id, position: Buffer.from(position), ack: false });
        } else if (frame[0] === 0x2d) {
          assert.ok(login&&frame.length>36);const z=frame.readInt32BE(5);
          assert.ok(z>=0&&z<=3&&frame.readInt32BE(1)===0,'chunk outside fixed fixture');
          const proofed=readOwnedCellColumn(frame,z,redRaw);
          if(chunks.has(z)){
            assert.ok(z===0&&walking==='return'&&!resident.has(0)&&proof.oldColumnForgetZ!==null&&
              proof.resubscribeZ===null&&lastZ>=32&&lastZ<48,
              'old view can resubscribe only one formerly retired initial column on actual reverse seam');
            assert.deepEqual(proofed,chunks.get(z));
            proof.resubscribeZ=lastZ;resident.add(0);
          }else{
            if(z===3){
              assert.ok(walking==='forward'&&lastZ>=16&&lastZ<32&&[0,1,2].every(c=>chunks.has(c)),
                'late stock column must follow actual grounded first seam from three-column baseline');
              proof.lateArrivalZ=lastZ;
            }else assert.equal(walking,'before','initial baseline must be fully present before trusted traversal');
            chunks.set(z,proofed);resident.add(z);++proof.columns;
          }
        } else if (frame[0]===0x25) {
          assert.ok(mayMove&&frame.length===9&&++irrelevantForgets<=100);
          const z=frame.readInt32BE(1),x=frame.readInt32BE(5);
          assert.ok(Math.abs(x)<=4&&z>=-4&&z<=7);
          if(x===0&&resident.has(z)){
            assert.ok(z===0&&walking==='forward'&&lastZ>=48&&proof.lateArrivalZ!==null&&proof.oldColumnForgetZ===null,
              'only initial column 0 may be naturally retired on forward view-center change');
            resident.delete(0);proof.oldColumnForgetZ=lastZ;
          }
        } else if ([0x52,0x08,0x54].includes(frame[0])) {
          throw Error('unloading, respawn or mutable terrain outside exact read-only witness');
        } else if (frame[0] === 0x2c) {
          assert.equal(frame.length, 9);
          const key = frame.readBigInt64BE(1);
          assert.ok(!inbound.has(key) && inbound.size < 4 && replied.size < 256);
          inbound.add(key);
        } else if (frame[0] === 0x3d && frame.length === 5) playPing = Buffer.from(frame.subarray(1));
      }
    },
    sent(frame) {
      bounded(frame);
      if (phase === 'hello') { assert.deepEqual(frame, HELLO); phase = 'version'; }
      else if (phase === 'version') {
        assert.ok(selected);
        assert.deepEqual(frame, LOGIN);
        phase = 'allow';
      } else if (phase === 'allow') {
        assert.ok(allowed);
        assert.deepEqual(frame, Buffer.from([8]));
        phase = 'server-finish';
      } else if (phase === 'config') {
        assert.ok(serverFinish);
        switch (frame[0]) {
          case 0: assert.ok(!clientInfo && frame.length > 8 && frame.length <= 64); clientInfo = true; break;
          case 7: assert.deepEqual(frame, Buffer.from([7, 0])); break;
          case 4: echo(frame, configToken); configToken = undefined; break;
          case 5: echo(frame, configPing); configPing = undefined; break;
          case 3:
            assert.ok(clientInfo && configFinish);
            assert.deepEqual(frame, Buffer.from([3]));
            proof.configurationFinished = true;
            phase = 'play';
            break;
          default: throw new Error('unsolicited configuration write');
        }
      } else if (phase === 'play') {
        assert.ok(login);
        const correction = pending[0];
        switch (frame[0]) {
          case 0: {
            const [id, next] = varint(frame, 1);
            assert.ok(correction && !correction.ack && id === correction.id && next === frame.length);
            correction.ack = true;
            break;
          }
          case 0x1f: {
            assert.ok(frame.length === 34 && [25, 29].every(at => Number.isFinite(frame.readFloatBE(at))));
            if (correction) {
              assert.ok(correction.ack && frame[33] === 0);
              assert.deepEqual(frame.subarray(1, 25), correction.position);
              ++proof.exactTeleportEchoes;
              pending.shift();
            } else {
              const [x, y, z] = [1, 9, 17].map(i => frame.readDoubleBE(i));
              if (!mayMove) {
                // Focus may publish initial grounded status without a
                // displacement. It is not evidence of the W traversal.
                assert.ok(frame[33] === 1 && close(x, 8.5) && close(y, 1) && close(z, 12.5));
                break;
              }
              const flags=frame[33],delta=z-lastZ;
              const yAngle=frame.readFloatBE(25),pAngle=frame.readFloatBE(29);
              assert.ok(flags===1||flags===3);
              assert.ok(close(x,8.5)&&close(y,1)&&close(yAngle,0,.05)&&close(pAngle,18,.05)&&
                z>=12.498&&z<=50.704&&Math.abs(delta)<=.85&&
                (walking==='forward'?delta>=-.004:delta<=.004));
              ++proof.movementReports;
              if(Math.abs(delta)>.01)++proof.displacementReports;
              if(flags&2){assert.ok(z>=50.498);++proof.horizontalCollisions;}
              if(z>=48)assert.ok(resident.has(3)&&proof.lateArrivalZ!==null,'walking into exact newly received column');
              poses.push({z,walking,grounded:true,collided:Boolean(flags&2)});
              lastZ=z;
            }
            break;
          }
          case 0x0b: assert.ok(frame.length === 5 && frame.readFloatBE(1) === 4); break;
          case 0x1c: {
            assert.equal(frame.length, 9);
            const key = frame.readBigInt64BE(1);
            assert.ok(inbound.delete(key));
            replied.add(key);
            proof.playHeartbeats = replied.size;
            break;
          }
          case 0x2d: echo(frame.subarray(1), playPing); playPing = undefined; break;
          case 0x2c:
            assert.ok(proof.exactTeleportEchoes > 0 && proof.columns > 0 && frame.length === 1 && proof.ready === 0);
            ++proof.ready;
            break;
          default: throw new Error('read-only Direct sent a gameplay write');
        }
      } else throw new Error('unexpected handshake write');
    },
  };
}
