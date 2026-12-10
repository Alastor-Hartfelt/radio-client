import {test} from 'node:test';
import assert from 'node:assert/strict';
import {lazyColumnWireAudit} from './owned-late-column-audit.mjs';

const identity=Buffer.from('RadioFixture');
const red=13247;
function vint(value){
  const out=[];
  do {out.push((value&127)|(value>127?128:0));value>>>=7;}while(value);
  return Buffer.from(out);
}
function column(z){
  const prefix=Buffer.alloc(10);prefix[0]=0x2d;prefix.writeInt32BE(z,5);
  const empty=Buffer.alloc(8);
  const slab=Buffer.alloc(2048);
  for(let q=0;q<16;q++)slab.writeBigUInt64BE(0x1111111111111111n,q*8);
  if(z===3)for(let y=1;y<=2;y++)slab.writeBigUInt64BE(0x111111n<<20n,(y*16+3)*8);
  const counts=Buffer.alloc(4);counts.writeUInt16BE(z===3?268:256);
  const filled=Buffer.concat([counts,Buffer.from([4,2,0]),vint(z===3?red:1),slab,Buffer.alloc(2)]);
  const sections=Buffer.concat(Array.from({length:24},(_,i)=>i===4?filled:empty));
  return Buffer.concat([prefix,vint(sections.length),sections,Buffer.alloc(7)]);
}
function pose(z,flags=1){
  const p=Buffer.alloc(34);p[0]=0x1f;
  p.writeDoubleBE(8.5,1);p.writeDoubleBE(1,9);p.writeDoubleBE(z,17);
  p.writeFloatBE(18,29);p[33]=flags;return p;
}
function forget(z){
  const p=Buffer.alloc(9);p[0]=0x25;p.writeInt32BE(z,1);return p;
}
function start(){
  const a=lazyColumnWireAudit(red);
  a.sent(Buffer.concat([Buffer.from('0102000100050001030805526164696f047465737400','hex'),
    Buffer.from([identity.length]),identity]));
  a.received(Buffer.from([2,0,5,3,8]));
  a.sent(Buffer.concat([Buffer.from([4,identity.length]),identity,Buffer.alloc(6)]));
  a.received(Buffer.concat([Buffer.from([5,identity.length]),identity,Buffer.alloc(18)]));
  a.sent(Buffer.from([8]));a.received(Buffer.from([9]));a.sent(Buffer.alloc(10));a.received(Buffer.from([3]));
  a.sent(Buffer.from([3]));a.received(Buffer.from([0x31]));
  const teleport=Buffer.alloc(62);teleport[0]=0x48;teleport[1]=1;
  pose(12.5,0).copy(teleport,2,1,25);
  a.received(teleport);a.sent(Buffer.from([0,1]));a.sent(pose(12.5,0));
  for(const z of [2,0,1])a.received(column(z));
  a.sent(Buffer.from([0x2c]));
  assert.equal(a.ready,true);
  return a;
}
function move(a,begin,end,delta){
  for(let z=begin;delta>0?z<end:z>end;z+=delta)a.sent(pose(z));
  a.sent(pose(end));
}
test('requires first genuine seam before exact stock late column',()=>{
  const early=start();assert.throws(()=>early.received(column(3)),/first seam/);
  const off=start();off.allowWalking();move(off,13,15.75,.5);assert.throws(()=>off.received(column(3)),/first seam/);
  const correct=start();correct.allowWalking();move(correct,13,16,.5);correct.received(column(3));
  assert.equal(correct.proof.lateArrivalZ,16);
  assert.deepEqual(correct.chunks.get(3).floor,[13247,13247,13247]);
  assert.deepEqual(correct.chunks.get(3).wall,[13247,13247]);
  assert.throws(()=>correct.received(column(3)),/only one formerly retired/);
});
test('optional old stock view resubscribe requires old Forget, physical new-column entry and reverse',()=>{
  const a=start();a.allowWalking();move(a,13,16,.5);
  a.received(column(3));
  assert.throws(()=>a.received(forget(0)),/naturally retired/);
  move(a,16.5,48,.5);a.received(forget(0));
  assert.equal(a.proof.oldColumnForgetZ,48);
  assert.equal(a.resident.has(0),false);
  assert.throws(()=>a.received(column(0)),/actual reverse/);
  move(a,48.5,50.625,.5);a.sent(pose(50.625,3));
  a.allowReturn();move(a,50.125,47.625,-.5);
  a.received(column(0));
  assert.equal(a.proof.resubscribeZ,47.625);
  assert.equal(a.resident.has(0),true);
  assert.equal(a.proof.columns,4);
  assert.throws(()=>a.sent(Buffer.from([0x3f,0])),/gameplay write/);
});
