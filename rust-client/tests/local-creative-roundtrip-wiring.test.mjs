// Deliberately mocked browser/UI and adapter tests; no actual Rust/gameplay claim.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { once } from 'node:events';
import { spawn } from 'node:child_process';
import { copyFile, mkdir, mkdtemp, readFile, rm, symlink, writeFile } from 'node:fs/promises';
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { tmpdir } from 'node:os';
import { createInterface } from 'node:readline';
import { setTimeout as delay } from 'node:timers/promises';
import { chromium } from 'playwright';
import WebSocket, { WebSocketServer } from 'ws';

const route='/local-direct-creative-roundtrip', pagePath='/local-creative-roundtrip.html';
async function runAdapter(working){
  const child=spawn(process.execPath,[resolve(working,'tests/serve-local-direct-creative-roundtrip.mjs'),
    '--authorize-disposable-creative-roundtrip'],{stdio:['ignore','pipe','inherit']});
  const exited=Promise.race([once(child,'exit'),once(child,'error')]).then(()=>true,()=>true);
  const lines=createInterface({input:child.stdout});
  const wait=new AbortController();
  try{
    const origin=await Promise.race([once(lines,'line').then(([line])=>new URL(line).origin),
      exited.then(()=>{throw Error('adapter exited during startup');}),
      delay(3800,null,{signal:wait.signal}).then(()=>{throw Error('adapter failed to listen');})]);
    return {child,origin,exited};
  }finally{wait.abort();lines.close();child.stdout.resume();}
}
async function stopAdapter(resource){
  if(!resource||resource.child.exitCode!==null||resource.child.signalCode!==null)return;
  resource.child.kill('SIGTERM');
  const wait=new AbortController();
  try{
    if(!await Promise.race([resource.exited,delay(1200,false,{signal:wait.signal})])){
      resource.child.kill('SIGKILL');await resource.exited;
    }
  }finally{wait.abort();}
}
async function rejectedUpgrade(origin,path,headers={},presentedOrigin=origin){
  const wire=new WebSocket(origin.replace('http:','ws:')+path,{origin:presentedOrigin,headers});
  const result=await Promise.race([
    new Promise(resolve=>{wire.once('error',()=>resolve('rejected'));wire.once('open',()=>resolve('open'));}),
    delay(1500,'timeout'),
  ]);
  wire.terminate();
  assert.equal(result,'rejected');
}

test('exact Creative mock ownership, opaque binary, and no abnormal close laundering',{timeout:40_000},async()=>{
  const root=fileURLToPath(new URL('../',import.meta.url));
  const tmp=await mkdtemp(resolve(tmpdir(),'radio-creative-adapter-'));
  let operator,browser,upstream;
  try{
    await mkdir(resolve(tmp,'tests'));
    await mkdir(resolve(tmp,'site/pkg'),{recursive:true});
    await symlink(resolve(root,'node_modules'),resolve(tmp,'node_modules'),'dir');
    for(const asset of [pagePath,'/local-creative-roundtrip.css','/local-creative-roundtrip.js'])
      await copyFile(resolve(root,asset.slice(1)),resolve(tmp,'site'+asset));
    const adapter='tests/serve-local-direct-creative-roundtrip.mjs';
    await copyFile(resolve(root,adapter),resolve(tmp,adapter));
    await writeFile(resolve(tmp,'site/webgpu.js'),'export {};');
    await writeFile(resolve(tmp,'site/pkg/radio_rust_web_bg.wasm'),Buffer.from('0061736d01000000','hex'));
    await writeFile(resolve(tmp,'site/pkg/radio_rust_web.js'),`
export default async function init(){ globalThis.mockImports=(globalThis.mockImports??0)+1; }
export function probe_eagler_local_creative_roundtrip() {
  const canvas=document.getElementById('game'), renderer=document.getElementById('status');
  let resolve, reject;
  const done=new Promise((ok,err)=>{resolve=ok;reject=err;});
  globalThis.mockPhase=(phase)=>{ canvas.dataset.creativeRoundtripStage=phase; };
  globalThis.mockDraw=()=>{ renderer.dataset.state='ready'; renderer.dataset.renderer='webgl2';
    canvas.dataset.fixtureRenderActive='true'; canvas.dataset.vertices='900'; };
  globalThis.mockFinish=(success)=>{ if(success)resolve('mock local end'); else reject(Error('mock abnormal')); };
  return {done};
}
`);
    upstream=new WebSocketServer({host:'127.0.0.1',port:30267,maxPayload:4096,perMessageDeflate:false});
    await once(upstream,'listening');
    let upstreamDials=0;
    upstream.on('connection',()=>++upstreamDials);
    operator=await runAdapter(tmp);
    const origin=operator.origin;
    assert.match(origin,/^http:\/\/127\.0\.0\.1:[1-9]\d{0,4}$/);
    for(const bad of ['/','/local-preview.html','/local-creative-roundtrip.html?alias=1',
      '/local-creative-roundtrip.html/','/local-direct-creative-roundtrip','/test-private.txt'])
      assert.equal((await fetch(origin+bad)).status,404,bad);
    const pageResponse=await fetch(origin+pagePath);
    assert.equal(pageResponse.status,200);
    assert.match(pageResponse.headers.get('content-security-policy'),/style-src 'self';/);
    assert.doesNotMatch(pageResponse.headers.get('content-security-policy'),/(?:^|\s)'unsafe-(?:eval|inline)'/);
    assert.equal((await fetch(origin+pagePath,{headers:{Authorization:'fixture-not-a-credential'}})).status,403);
    assert.equal((await fetch(origin+pagePath,{headers:{Origin:'http://127.0.0.1:9'}})).status,403);
    await rejectedUpgrade(origin,route+'?alias=1');
    await rejectedUpgrade(origin,'/local-direct-preview');
    await rejectedUpgrade(origin,route,{Cookie:'fixture-not-a-credential'});
    await rejectedUpgrade(origin,route,{},'http://127.0.0.1:9');
    assert.equal(upstreamDials,0,'invalid routes did not touch the fixed local fixture');

    browser=await chromium.launch({args:['--disable-background-networking','--no-first-run']});
    for(const outcome of ['earlyResolve','observedFailure','observedResolve']){
      const page=await browser.newPage({viewport:{width:1000,height:700}});
      const errors=[];
      page.on('pageerror', error=>errors.push(error.message));
      await page.goto(origin+pagePath);
      const join=page.locator('#local-join'),state=page.locator('#local-session-status'),
        guidance=page.locator('#local-creative-stage');
      await join.dispatchEvent('click');
      assert.equal(await state.getAttribute('data-state'),'idle');
      assert.equal(await page.evaluate(()=>globalThis.mockImports),undefined,'untrusted join is inert');
      await join.click();
      await page.locator('#local-session-status[data-state="connecting"]').waitFor({timeout:2500});
      // Imported at a real trusted gesture, but no active UI before a current render.
      for(let n=0;n<30&&!await page.evaluate(()=>typeof globalThis.mockDraw==='function');++n)await delay(35);
      await page.evaluate(()=>mockPhase('break-aim'));
      assert.equal(await guidance.isHidden(),true);
      await page.evaluate(()=>mockDraw());
      await page.locator('#local-session-status[data-state="active"]').waitFor({timeout:2500});
      await page.locator('#local-creative-stage[data-stage="break-aim"]').waitFor({timeout:2500});
      assert.match(await guidance.textContent(),/left-click once/);
      if(outcome!=='earlyResolve'){
        await page.evaluate(()=>mockPhase('breaking'));
        await page.locator('#local-creative-stage[data-stage="breaking"]').waitFor({timeout:2500});
        await page.evaluate(()=>mockPhase('gameplay-verified'));
        await page.locator('#local-creative-stage[data-stage="gameplay-verified"]').waitFor({timeout:2500});
        assert.equal(await state.getAttribute('data-state'),'active','gameplay UI does not attest endpoint closure');
      }
      await page.evaluate(ok=>mockFinish(ok),outcome!=='observedFailure');
      const end=outcome==='observedResolve'?'closed':'error';
      await page.locator(`#local-session-status[data-state="${end}"]`).waitFor({timeout:2500});
      assert.equal(await guidance.isHidden(),true);
      assert.equal(await join.isDisabled(),true);
      assert.equal(await page.evaluate(()=>mockImports),1);
      if(end==='closed')assert.match(await state.textContent(),/does not verify upstream closure/);
      assert.deepEqual(errors,[]);
      await page.close();
    }
    await browser.close();browser=undefined;

    const bin=Buffer.from([0,0xf0,0x80,0x52]), response=Buffer.from([0xf1,0,0xff,0x15]);
    // One exact upstream fixture per adapter process. No local second browser.
    for(const normal of [true,false]){
      if(!normal)operator=await runAdapter(tmp);
      const target=operator.origin.replace('http:','ws:')+route;
      const connected=once(upstream,'connection');
      const local=new WebSocket(target,{origin:operator.origin});
      await once(local,'open');
      const [peer]=await connected;
      const upstreamBytes=once(peer,'message');
      local.send(bin,{binary:true});
      assert.deepEqual(await upstreamBytes,[bin,true]);
      const downstreamBytes=once(local,'message');
      peer.send(response,{binary:true});
      assert.deepEqual(await downstreamBytes,[response,true]);
      await rejectedUpgrade(operator.origin,route);
      const end=once(local,'close');
      if(normal)peer.close(1000,'synthetic normal');
      else peer.terminate();
      const [code,reason]=await end;
      assert.equal(code,normal?1000:1011);
      assert.equal(reason.length,0,'opaque upstream reasons are not delivered');
      await rejectedUpgrade(operator.origin,route); // No reload/rejoin to the same adapter.
      await stopAdapter(operator);
      operator=undefined;
    }
    assert.equal(upstreamDials,2);
  }finally{
    await browser?.close();
    await stopAdapter(operator);
    for(const ws of upstream?.clients??[])ws.terminate();
    if(upstream)await new Promise(resolve=>upstream.close(resolve));
    await rm(tmp,{recursive:true,force:true});
  }
});
