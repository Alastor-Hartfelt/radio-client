import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import vm from 'node:vm';

const source=readFileSync(new URL('../local-survival-sandbox.js',import.meta.url),'utf8')
  .replace('import("./pkg/radio_rust_web.js")','fixtureImport()');
const exact='http://127.0.0.1:22000/local-survival-sandbox.html';
const secureExact='https://127.0.0.1:22000/local-secure-survival.html';
const settle=()=>new Promise(resolve=>setImmediate(resolve));
function make({href=exact,responses=[204],holdWarm=false,secureContext=false}={}) {
  let imports=0,clock=0,sequence=0;
  const timers=new Map(), observers=new Set(), sessions=[], requests=[];
  const body={}; let focus=body; let releaseWarm;
  const warm=holdWarm ? new Promise(ok=>{releaseWarm=ok;}) : Promise.resolve();
  const ids=['local-join','local-leave','local-session-status','local-survival-sandbox-stage','game','status'];
  const elements=new Map(ids.map(id=>{
    const handlers=new Map();
    const node={dataset:{}, disabled:true, hidden:true,textContent:'',
      addEventListener:(type,callback)=>handlers.set(type,callback),
      focus:()=>{focus=node;},
      click:isTrusted=>{
        const event={isTrusted,target:node,currentTarget:node};
        handlers.get('click')?.(event);
        event.currentTarget=null;
      }};
    return [id,node];
  }));
  const [join,leave,status,stage,canvas,renderer]=ids.map(id=>elements.get(id));
  const location={href};
  vm.runInNewContext(source,{
    location, isSecureContext:secureContext,
    document:{body,get activeElement(){return focus;},getElementById:id=>elements.get(id)},
    MutationObserver:class {
      constructor(callback){this.callback=callback;}
      observe(){observers.add(this);}
      disconnect(){observers.delete(this);}
    },
    performance:{now:()=>clock},
    setTimeout:(callback,delay)=>{timers.set(++sequence,{callback,at:clock+delay});return sequence;},
    AbortSignal:{timeout:()=>Object.freeze({})},
    fetch:async(path,init)=>{
      requests.push({path,init,clock});
      if (!responses.length) throw new Error('capacity');
      return {status:responses.shift()};
    },
    fixtureImport:async()=>{
      imports++;
      const start=kind=>event=>{
        assert.ok(event.isTrusted&&event.target===join&&event.currentTarget===join&& !join.disabled);
        let resolve,reject,leaves=0;
        const done=new Promise((ok,no)=>{resolve=ok;reject=no;});
        sessions.push({kind,resolve,reject,get leaves(){return leaves;}});
        return {done,leave:event=>{
          assert.ok(event.isTrusted&&event.target===leave&&event.currentTarget===leave&&!leave.disabled);
          leaves++;return true;
        }};
      };
      return {default:()=>warm,probe_eagler_local_survival_sandbox:start('local'),
        probe_eagler_local_secure_survival:start('tls')};
    },
  });
  return {location,join,leave,status,stage,canvas,sessions,requests,imports:()=>imports,
    releaseWarm,
    frame:(state,count)=>{
      Object.assign(renderer.dataset,{state:'ready',renderer:'webgl2'});
      Object.assign(canvas.dataset,{survivalSandboxState:state,survivalSandboxConfirmed:count,
        survivalSandboxInputReady:'true',fixtureRenderActive:'true',vertices:'36'});
      for (const observer of observers) observer.callback();
    },
    tick:async millis=>{
      clock+=millis;
      for (const [id,{callback,at}] of timers) if (at<=clock){timers.delete(id);callback();}
      await settle();
    }};
}
for (const href of [exact+'?x',exact+'#x',exact.replace('127.0.0.1','localhost'),
  exact.replace(':22000',':022000'),exact.replace(':22000',':65536')]) {
  const app=make({href});
  app.join.click(true);await settle();
  assert.equal(app.status.dataset.state,'blocked');
  assert.equal(app.imports(),0);
}

const tls=make({href:secureExact,secureContext:true});
await settle();assert.equal(tls.join.disabled,false);
tls.join.click(false);tls.join.click(true);tls.join.click(true);
assert.deepEqual(tls.sessions.map(s=>s.kind),['tls']);
for (const [href,secureContext] of [
  [secureExact,false], [secureExact+'#hash',true], [secureExact.replace('https:', 'http:'),true],
  [secureExact.replace(':22000', ':443'),true],
  [secureExact.replace('local-secure-survival','local-survival-sandbox'),true],
]) {
  const rejected=make({href,secureContext});
  await settle();assert.equal(rejected.imports(),0);
  assert.equal(rejected.status.dataset.state,'blocked');
}
const changed=make({href:secureExact,secureContext:true,holdWarm:true});
changed.location.href=exact;changed.releaseWarm();await settle();
assert.equal(changed.join.disabled,true);
changed.join.click(true);assert.equal(changed.sessions.length,0);

const app=make({holdWarm:true});
assert.equal(app.join.disabled,true);app.join.click(true);assert.equal(app.sessions.length,0);
app.releaseWarm();await settle();assert.equal(app.join.disabled,false);
app.join.click(false);app.join.click(true);app.join.click(true);assert.equal(app.sessions.length,1);
assert.equal(app.status.dataset.state,'connecting');
app.frame('forged','2');assert.equal(app.stage.hidden,true);
app.frame('waiting','<html>');assert.equal(app.status.dataset.state,'active');
assert.doesNotMatch(app.stage.textContent,/<html>|Confirmed breaks/);
app.frame('holding','1');assert.match(app.stage.textContent,/Keep holding.*Confirmed breaks: 1/);
app.frame('pending','2');assert.match(app.stage.textContent,/Waiting.*Confirmed breaks: 2/);
app.leave.click(false);app.leave.click(true);app.leave.click(true);assert.equal(app.sessions[0].leaves,1);
app.sessions[0].resolve('Direct local Survival sandbox left');await settle();
assert.equal(app.status.dataset.state,'closed');assert.match(app.status.textContent,/upstream close was not verified/);
assert.equal(app.join.disabled,true);assert.equal(app.stage.hidden,true);assert.deepEqual(Object.keys(app.canvas.dataset),[]);
app.join.click(true);assert.equal(app.sessions.length,1);assert.equal(app.requests.length,0);
for(const [didLeave,result] of [[false,'Direct local Survival sandbox left'],[true,'wrong native result']]){
  const a=make();await settle();a.join.click(true);a.frame('ready','0');
  if(didLeave)a.leave.click(true);
  a.sessions[0].resolve(result);await settle();
  assert.equal(a.status.dataset.state,'error');assert.equal(a.status.dataset.canJoin,'false');
}
console.log('Static Survival sandbox UI: exact prewarm and synchronous enabled target, one trusted Join/Leave, native hold/pending stages, false completion rejected.');
