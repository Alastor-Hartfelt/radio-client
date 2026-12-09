import assert from 'node:assert/strict';
import test from 'node:test';
import { directCreativeAudit, parseDirectCreativeArgs, runDirectCreativeSmoke } from './local-direct-creative-break-smoke.mjs';

const proxy = '--proxy-port';
const creative = '--authorize-one-creative-stone-break';
test('Direct creative operator requires specific mutation consent for one numeric loopback proxy', () => {
  assert.deepEqual(parseDirectCreativeArgs(['--help']), { help: true });
  assert.deepEqual(parseDirectCreativeArgs([proxy,'30267',creative]), { proxyPort: 30267, authorized: true });
  for (const opts of [
    [], [proxy,'30267'], [creative], [proxy,'30267','--authorize-disposable-direct-backend'],
    [proxy,'30267',creative,creative], [proxy,'30267',proxy,'30268',creative],
    [proxy,'0',creative], [proxy,'65536',creative], [proxy,'030267',creative],
    [proxy,' localhost',creative], [proxy,'127.0.0.1:30267',creative],
    [proxy,'ws://127.0.0.1:30267/',creative],
  ]) assert.throws(() => parseDirectCreativeArgs(opts), opts.join(' '));
});

test('programmatic Direct creative entry refuses unapproved or invalid destinations before setup', async () => {
  for (const opts of [
    { proxyPort: 30267 }, { proxyPort: 30267, authorized: false },
    { proxyPort: 30267, authorized: 'true' }, { proxyPort: '30267', authorized: true },
    { proxyPort: Infinity, authorized: true },
  ]) {
    await assert.rejects(runDirectCreativeSmoke(opts), /authorization|numeric loopback proxy port/i);
  }
});

function preparedDirect() {
  const author = Buffer.from('RadioFixture');
  const audit = directCreativeAudit();
  const hello = Buffer.concat([Buffer.from('0102000100050001030805526164696f047465737400','hex'),
    Buffer.from([author.length]),author]);
  audit.sent(hello);
  audit.received(Buffer.from([2,0,5,3,8]));
  audit.sent(Buffer.concat([Buffer.from([4,author.length]),author,Buffer.alloc(6)]));
  audit.received(Buffer.concat([Buffer.from([5,author.length]),author,Buffer.alloc(18)]));
  audit.sent(Buffer.from([8]));
  audit.received(Buffer.from([9]));
  audit.sent(Buffer.from('0005656e5f75730800017f01000000','hex'));
  audit.received(Buffer.from([3]));
  audit.sent(Buffer.from([3]));
  audit.received(Buffer.from([0x31]));
  const correction = Buffer.alloc(62);
  correction.set([0x48,45]);
  [8.5,1,12.5].forEach((v,i)=>correction.writeDoubleBE(v,2+i*8));
  correction.writeFloatBE(180,50);
  correction.writeFloatBE(22,54);
  audit.received(correction);
  audit.sent(Buffer.from([0,45]));
  audit.sent(pose(12.5,0));
  audit.received(Buffer.from([0x2d,...Buffer.alloc(12)]));
  return audit;
}

function pose(z,flags) {
  const bytes = Buffer.alloc(34);
  bytes[0] = 0x1f;
  [8.5,1,z].forEach((v,i)=>bytes.writeDoubleBE(v,1+i*8));
  bytes.writeFloatBE(180,25);
  bytes.writeFloatBE(22,29);
  bytes[33] = flags;
  return bytes;
}

test('scoped Direct Creative audit requires wall, aimed permitted break, exact ACK and AIR, then fresh passage', () => {
  const a=preparedDirect();
  const start=Buffer.from('290000000200000080010301','hex');
  const air=Buffer.from('08000002000000800100','hex');
  assert.throws(()=>a.sent(start), 'cannot break before a wall or an aimed click');
  assert.throws(()=>a.beginBacking(), 'cannot aim before a wall witness');
  a.beginWall();
  for (const z of [11.8,11.1,10.4,9.7]) a.sent(pose(z,1));
  a.sent(pose(9.45,3));
  a.beginBacking();
  for (const z of [10.1,10.8,11.5]) a.sent(pose(z,1));
  a.permitClick();
  const other=Buffer.from(start); other[8]^=0x10;
  assert.throws(()=>a.sent(other), 'wrong client target is not covered by approval');
  a.sent(start);
  assert.throws(()=>a.sent(start), 'second write is not covered');
  a.sent(Buffer.from([0x3f,0]));
  assert.throws(()=>a.received(Buffer.from([4,2])), 'wrong acknowledgement is not proof');
  a.received(Buffer.from([4,1]));
  assert.throws(()=>a.beginPassage(), 'acknowledgement alone is not authority');
  const unrelated=Buffer.from(air); unrelated[8]^=0x10;
  assert.throws(()=>a.received(unrelated), 'unrelated AIR is not authority');
  a.received(air);
  a.beginPassage();
  for (const z of [10.8,10.1,9.4,8.7,8.0,7.3]) a.sent(pose(z,1));
  assert.deepEqual([a.proof.starts,a.proof.swings,a.proof.acks,a.proof.air],[1,1,1,1]);
  assert.equal(a.proof.passed,true);
});
