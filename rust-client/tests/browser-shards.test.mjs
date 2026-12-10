import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {test} from 'node:test';
import {parseBrowserSuite,runBrowserShards} from '../scripts/test-browser-shards.mjs';

const serial=JSON.parse(await readFile(new URL('../package.json',import.meta.url),'utf8')).scripts['test:browser:serial'];

test('canonical serial list is exactly covered by two independent browser shards',async()=>{
  const plan=parseBrowserSuite(serial);
  const runs=[],messages=[];
  const result=await runBrowserShards(plan,async(test)=>{runs.push(test.command);},m=>messages.push(m));
  assert.deepEqual(result.flatMap(r=>r.commands),serial.split(' && '));
  assert.equal(runs.length,new Set(runs).size);
  assert.equal(messages.filter(m=>m.includes('PASSED')).length,runs.length);
  assert.equal(result.flatMap(r=>r.commands).at(-1),'RADIO_TEST_OPERATOR_SMOKE=1 node --test tests/local-wisp-operator-smoke.test.mjs');
  assert.equal(plan.flat().filter(r=>r.operator).length,1);
  assert.equal(plan.flat().find(r=>r.operator).argv[0],'--test');
});

test('no shell or unrecognized command can enter the exact suite',()=>{
  for(const bad of ['node -e tests/a.mjs','node tests/../no.mjs','node tests/a.mjs;evil','bash tests/a.mjs','RADIO_ANY=1 node tests/a.mjs']){
    assert.throws(()=>parseBrowserSuite(serial.replace(/^.+? &&/,bad+' &&')),/Unexpected serial/);
  }
  assert.throws(()=>parseBrowserSuite(serial.replace('node tests/local-door-fixture.mjs --coarse-without-touch','node tests/unrelated.mjs')),/shard boundary/);
  assert.throws(()=>parseBrowserSuite(serial+' && '+serial.split(' && ')[0]),/Duplicate/);
});

test('fails the integrated stage while letting the other shard report',async()=>{
  const plan=parseBrowserSuite(serial),run=[];
  await assert.rejects(runBrowserShards(plan,async entry=>{
    run.push(entry.command);
    if(entry===plan[0][0])throw Error('first browser test failed');
  }),AggregateError);
  assert.ok(!run.includes(plan[0][1].command));
  assert.ok(run.includes(plan[1].at(-1).command));
});
