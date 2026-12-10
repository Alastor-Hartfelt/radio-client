// Exact browser suite from package.json, using two disjoint sequential paths.
// There is no shell, late command rewriting, or silent skipping of results.
import {spawn} from 'node:child_process';
import {readFile} from 'node:fs/promises';
import {fileURLToPath, pathToFileURL} from 'node:url';

const BOUNDARY = 'node tests/local-door-fixture.mjs --coarse-without-touch';
const OPERATOR = 'RADIO_TEST_OPERATOR_SMOKE=1 ';
const FILE = /^tests\/[A-Za-z0-9_-]+(?:\.test)?\.mjs$/;
const ARG = /^(?:--[a-z][a-z0-9-]*(?:=[a-z0-9-]+)?|[a-z][a-z0-9-]*)$/;

export function parseBrowserSuite(script){
  if(typeof script!=='string'||!script.length) throw Error('Missing serial Chromium suite.');
  const commands=script.split(' && ');
  if(new Set(commands).size!==commands.length)throw Error('Duplicate serial Chromium command.');
  const cut=commands.indexOf(BOUNDARY);
  if(cut<=0||cut>=commands.length-1)throw Error('Expected distinct browser shard boundary.');
  const checked=commands.map(command=>{
    const isOperator=command.startsWith(OPERATOR);
    const [exec,...argv]=command.slice(isOperator?OPERATOR.length:0).split(' ');
    const nodeTests=argv[0]==='--test';
    const fileOffset=nodeTests?1:0;
    if(exec!=='node'||!FILE.test(argv[fileOffset]??'')||
      !argv.slice(fileOffset).every(arg=>nodeTests?FILE.test(arg):FILE.test(arg)||ARG.test(arg))){
      throw Error('Unexpected serial browser command: '+command);
    }
    return {command,argv,operator:isOperator};
  });
  return [checked.slice(0,cut),checked.slice(cut)];
}

export async function runBrowserShards(plan,execute,log=()=>{},{sequential=false}={}){
  if(plan.length!==2||plan.some(part=>part.length===0)||typeof sequential!=='boolean'){
    throw Error('Expected two nonempty browser shards and a defined execution mode.');
  }
  const runOne=async(part,index)=>{
    const label=`browser ${index+1}/${plan.length}`;
    const started=performance.now();
    const records=[];
    for(const test of part){
      log(`[${label}] RUN ${test.command}`);
      await execute(test);
      records.push(test.command);
      log(`[${label}] PASSED ${test.command}`);
    }
    return {commands:records,milliseconds:Math.round(performance.now()-started)};
  };
  let results;
  if(sequential){
    // The hosted runner uses software WebGL. Do not have two independent
    // Chromium processes compete for its CPU while exact draw/input gates
    // are proving newly rendered world state. Still report each shard.
    log('Exact Chromium scheduler: one hosted runner slot.');
    results=[];
    for(const [index,part] of plan.entries()){
      const [record]=await Promise.allSettled([runOne(part,index)]);
      results.push(record);
    }
  }else{
    results=await Promise.allSettled(plan.map(runOne));
  }
  const failed=results.filter(result=>result.status==='rejected');
  if(failed.length)throw new AggregateError(failed.map(result=>result.reason),'At least one exact browser shard failed.');
  return results.map(result=>result.value);
}

function execNode(test,cwd){
  return new Promise((resolve,reject)=>{
    const child=spawn(process.execPath,test.argv,{
      cwd,stdio:'inherit',
      env:test.operator?{...process.env,RADIO_TEST_OPERATOR_SMOKE:'1'}:process.env,
    });
    child.once('error',reject);
    child.once('close',(code,signal)=>{
      if(code===0)resolve();
      else reject(Error(`${test.command}: exit ${code??signal??'unknown'}`));
    });
  });
}

if(process.argv[1]&&import.meta.url===pathToFileURL(process.argv[1]).href){
  try{
    const root=new URL('../',import.meta.url);
    const pkg=JSON.parse(await readFile(new URL('package.json',root),'utf8'));
    const suite=parseBrowserSuite(pkg.scripts?.['test:browser:serial']);
    const cwd=fileURLToPath(root);
    const results=await runBrowserShards(suite,test=>execNode(test,cwd),console.log,
      {sequential:process.env.GITHUB_ACTIONS==='true'});
    console.log('Exact Chromium shards complete: '+results.map(r=>`${r.commands.length} commands in ${r.milliseconds} ms`).join('; '));
  }catch(err){console.error(err);process.exitCode=1;}
}
