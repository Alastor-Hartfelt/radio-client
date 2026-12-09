import assert from 'node:assert/strict';
import { test } from 'node:test';
import { directObserveAudit, isNormalDirectClose, parseDirectObserveArgs } from './local-direct-observe-smoke.mjs';
const flag = '--authorize-disposable-direct-backend';
test('mandatory consent, no short-duration mode, no external endpoint', () => {
  assert.deepEqual(parseDirectObserveArgs(['--proxy-port', '30267', flag]), { proxyPort: 30267, authorized: true });
  for (const options of [['--proxy-port','30267'],['--proxy-port','030267',flag],
    ['--proxy-port','localhost',flag],['--proxy-port','30267',flag,'--observe-ms','1000'],
    [flag,flag,'--proxy-port','30267'],['--proxy-port','65536',flag]]) {
    assert.throws(() => parseDirectObserveArgs(options));
  }
});
const name=Buffer.from('RadioFixture');
const hello=Buffer.concat([Buffer.from('0102000100050001030805526164696f047465737400','hex'),Buffer.from([12]),name]);
const login=Buffer.concat([Buffer.from([4,12]),name,Buffer.alloc(6)]);
const ping = value => {
  const body = Buffer.alloc(9); body[0] = 0x2c; body.writeBigInt64BE(value,1); return body;
};
const pong = value => { const body=ping(value); body[0]=0x1c; return body; };
const pose = (z,flags) => {
  const b = Buffer.alloc(34); b[0] = 0x1f;
  [8.5,1,z].forEach((v,i)=>b.writeDoubleBE(v,1+i*8)); b.writeFloatBE(180,25); b[33]=flags; return b;
};
const correction=Buffer.alloc(62); correction.set([0x48,45]);
[8.5,1,12.5].forEach((v,i)=>correction.writeDoubleBE(v,2+i*8));
correction.writeFloatBE(180,50);
function opened() {
  const a=directObserveAudit();
  a.sent(hello); a.received(Buffer.from([2,0,5,3,8]));
  a.sent(login); a.received(Buffer.concat([Buffer.from([5,12]),name,Buffer.alloc(18)]));
  a.sent(Buffer.from([8])); a.received(Buffer.from([9]));
  a.sent(Buffer.from('0005656e5f75730800017f01000000','hex'));
  a.received(Buffer.from([3])); a.sent(Buffer.from([3]));
  a.received(Buffer.from([0x31])); a.received(correction);
  a.sent(Buffer.from([0,45])); a.sent(pose(12.5,0));
  a.received(Buffer.from([0x2d,...Buffer.alloc(12)]));
  return a;
}
test('echoes exact signed Play KeepAlive and counts distinct challenges only', () => {
  const first=opened(), second=opened();
  assert.ok(first.ready);
  assert.throws(()=>first.sent(pong(-2n)));
  for (const v of [-0x7000000000000000n,-0x7000000000000000n,0x7fffffffffffffffn]) {
    first.received(ping(v)); first.sent(pong(v));
  }
  assert.equal(first.proof.playHeartbeats,2);
  assert.equal(second.proof.playHeartbeats,0);
});
test('requires trusted harness arming for wall-path wire movement; unrelated writes fail', () => {
  const a=opened();
  assert.throws(()=>a.sent(pose(11.8,1)));
  a.sent(pose(12.5,1)); assert.equal(a.proof.movementReports,0);
  assert.throws(()=>a.sent(Buffer.from([0x3f,0])));
  a.allowWalking();
  a.sent(pose(11.8,1)); a.sent(pose(11.1,1)); a.sent(pose(10.4,1)); a.sent(pose(9.7,1)); a.sent(pose(9.45,3));
  assert.equal(a.proof.horizontalCollisions,1);
  assert.throws(()=>a.sent(pose(8.9,3)));
  assert.throws(()=>a.received(correction));
});

test('only one clean browser-native close event with 1000 qualifies', () => {
  assert.ok(isNormalDirectClose([{code:1000,clean:true}]));
  for (const invalid of [[], [{code:1006,clean:false}], [{code:1000,clean:false}], [{code:1011,clean:true}],
    [{code:1000,clean:true},{code:1000,clean:true}]]) assert.equal(isNormalDirectClose(invalid),false);
});
