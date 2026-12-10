import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {test} from 'node:test';
import vm from 'node:vm';

const source=readFileSync(new URL('../local-secure-craft.js',import.meta.url),'utf8')
  .replace('import("./pkg/radio_rust_web.js")','testImport()');
const href='https://127.0.0.1:30290/local-secure-craft.html';
const tick=()=>new Promise(resolve=>setImmediate(resolve));
function fixture({url=href,secure=true,hold=false}={}){
  const observers=new Set(), listeners=new Map(), body={};
  let imports=0, starts=0, focus=body, release, reject;
  const warm=hold?new Promise(resolve=>{release=resolve;}):Promise.resolve();
  const nodes=Object.fromEntries(['local-join','local-session-status','status','game'].map(id=>[id,{
    id,disabled:true,dataset:{},textContent:'',
    addEventListener(type,callback){listeners.set(id+':'+type,callback);},
    focus(){focus=this;},
  }]));
  const join=nodes['local-join'];
  vm.runInNewContext(source,{
    globalThis:{isSecureContext:secure},location:{href:url},
    document:{getElementById:id=>nodes[id],body,get activeElement(){return focus;}},
    MutationObserver:class{
      constructor(callback){this.callback=callback;}
      observe(){observers.add(this);}
      disconnect(){observers.delete(this);}
    },
    testImport:async()=>{
      ++imports;
      return {default:()=>warm,probe_eagler_local_secure_craft(event){
        assert.equal(event.isTrusted,true);
        assert.equal(event.currentTarget,join);
        assert.equal(join.disabled,false);
        ++starts;
        return new Promise((_,rejector)=>{reject=rejector;});
      }};
    },
  });
  return {join,release,get imports(){return imports;},get starts(){return starts;},
    status:nodes['local-session-status'], get active(){return focus;},
    click(isTrusted){return listeners.get('local-join:click')?.({isTrusted,currentTarget:join});},
    frame({renderer='webgl2',active='true',vertices='12'}={}){
      Object.assign(nodes.status.dataset,{state:'ready',renderer});
      Object.assign(nodes.game.dataset,{fixtureRenderActive:active,vertices});
      for(const observer of observers)observer.callback();
    },
    fail(){reject(Error('private session ended'));},
  };
}
test('noncanonical URL or insecure context never warms the secure craft package',async()=>{
  for(const options of [
    {url:href+'#other'}, {url:href.replace('127.0.0.1','localhost')},
    {url:href.replace(':30290',':443')}, {url:href.replace('https:','http:')},
    {url:href.replace('local-secure-craft','local-craft')}, {secure:false},
  ]){
    const app=fixture(options);
    await app.click(true);
    await tick();
    assert.equal(app.imports,0);
    assert.equal(app.starts,0);
    assert.equal(app.status.dataset.state,'blocked');
  }
});
test('prewarm and fake clicks never dial; one trusted enabled Join, real frame, terminal failure',async()=>{
  const app=fixture({hold:true});
  await app.click(true);
  assert.equal(app.starts,0);
  assert.equal(app.join.disabled,true);
  app.release();
  await tick();
  assert.equal(app.starts,0);
  assert.equal(app.join.disabled,false);
  await app.click(false);
  assert.equal(app.starts,0);
  const session=app.click(true);
  assert.equal(app.starts,1);
  assert.equal(app.join.disabled,true);
  for(const frame of [{renderer:'webgpu'},{active:'false'},{vertices:'0'}]){
    app.frame(frame);
    assert.equal(app.status.dataset.state,'connecting');
  }
  app.frame();
  assert.equal(app.active.id,'game');
  assert.equal(app.status.dataset.state,'active');
  await app.click(true);
  assert.equal(app.starts,1);
  app.fail();
  await session;
  assert.equal(app.status.dataset.state,'error');
  assert.equal(app.join.disabled,true);
  assert.match(app.status.textContent,/No successful recipe is assumed/);
});
