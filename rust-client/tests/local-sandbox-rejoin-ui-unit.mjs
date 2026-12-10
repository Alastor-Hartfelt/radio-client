import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import vm from 'node:vm';

const source=readFileSync(new URL('../local-sandbox.js',import.meta.url),'utf8')
  .replace('import("./pkg/radio_rust_web.js")','fixtureImport()');
const exact='http://127.0.0.1:22000/local-sandbox.html';
const secureExact='https://127.0.0.1:22000/local-secure-sandbox.html';
const settle=()=>new Promise(resolve=>setImmediate(resolve));
function make({href=exact,responses=[204],holdWarm=false,secureContext=false}={}) {
  let imports=0,clock=0,sequence=0;
  const timers=new Map(), observers=new Set(), sessions=[], requests=[];
  const body={}; let focus=body; let releaseWarm;
  const warm=holdWarm ? new Promise(ok=>{releaseWarm=ok;}) : Promise.resolve();
  const ids=['local-join','local-leave','local-session-status','local-sandbox-stage','game','status'];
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
      return {default:()=>warm,probe_eagler_local_sandbox:start('local'),
        probe_eagler_local_secure_sandbox:start('tls')};
    },
  });
  return {location,join,leave,status,stage,canvas,sessions,requests,imports:()=>imports,
    releaseWarm,
    frame:(state,count)=>{
      Object.assign(renderer.dataset,{state:'ready',renderer:'webgl2'});
      Object.assign(canvas.dataset,{sandboxState:state,sandboxConfirmed:count,
        sandboxActionState:'owned',sandboxInputReady:'true',fixtureRenderActive:'true',vertices:'36'});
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
const secure=make({href:secureExact,secureContext:true});
await settle();assert.equal(secure.join.disabled,false);
secure.join.click(false);secure.join.click(true);
assert.deepEqual(secure.sessions.map(s=>s.kind),['tls']);
secure.frame('ready','1');secure.leave.click(true);
secure.sessions[0].resolve('Direct local sandbox left');await settle();
await secure.tick(1000);
assert.equal(secure.requests.length,1);
assert.equal(secure.requests[0].path,'/local-secure-sandbox-rejoin');
assert.equal(secure.requests[0].init.referrer,secureExact);
secure.join.click(true);
assert.deepEqual(secure.sessions.map(s=>s.kind),['tls','tls']);
for (const [href,secureContext] of [
  [secureExact,false], [secureExact+'#hash',true], [secureExact.replace('https:', 'http:'),true],
  [secureExact.replace(':22000', ':443'),true],
  [secureExact.replace('local-secure-sandbox','local-sandbox'),true],
]) {
  const rejected=make({href,secureContext}); await settle();
  assert.equal(rejected.imports(),0);assert.equal(rejected.status.dataset.state,'blocked');
}
const changed=make({href:secureExact,secureContext:true,holdWarm:true});
changed.location.href=exact; changed.releaseWarm();await settle();
assert.equal(changed.join.disabled,true);
changed.join.click(true);assert.equal(changed.sessions.length,0);

const app=make({responses:[425,204],holdWarm:true});
assert.equal(app.join.disabled,true);
app.join.click(true);
assert.equal(app.sessions.length,0);
app.releaseWarm();
await settle();
assert.equal(app.imports(),1);
assert.equal(app.status.dataset.canJoin,'true');
app.join.click(false);
app.join.click(true);
app.join.click(true);
assert.equal(app.sessions.length,1);
assert.equal(app.join.disabled,true);
app.frame('ready','3');
assert.equal(app.status.dataset.state,'active');
assert.match(app.stage.textContent,/Confirmed edits: 3/);
app.leave.click(false);
app.leave.click(true);
app.leave.click(true);
assert.equal(app.sessions[0].leaves,1);
app.sessions[0].resolve('Direct local sandbox left');
await settle();
assert.equal(app.status.dataset.state,'cooldown');
assert.equal(app.stage.hidden,true);
assert.deepEqual(Object.keys(app.canvas.dataset),[]);
await app.tick(999);
app.join.click(true);
assert.equal(app.sessions.length,1);
assert.equal(app.requests.length,0);
await app.tick(1);
assert.equal(app.requests.length,1);
assert.equal(app.join.disabled,true);
await app.tick(100);
assert.equal(app.requests.length,2);
assert.equal(app.requests[0].path,'/local-sandbox-rejoin');
assert.equal(app.requests[0].init.mode,'same-origin');
assert.equal(app.requests[0].init.redirect,'error');
assert.equal(app.requests[0].init.referrer,exact);
assert.equal(app.requests[0].init.credentials,'omit');
assert.equal(app.status.dataset.state,'closed');
assert.match(app.join.textContent,/again/);
assert.equal(app.sessions.length,1);
app.join.click(false);
assert.equal(app.sessions.length,1);
app.join.click(true);
assert.equal(app.sessions.length,2);
assert.equal(app.imports(),1);
assert.equal(app.stage.hidden,true);
app.frame('ready','0');
assert.match(app.stage.textContent,/Confirmed edits: 0/);
app.leave.click(true);
app.sessions[1].resolve('Direct local sandbox left');
await settle();
await app.tick(2000);
assert.equal(app.status.dataset.state,'closed');
assert.equal(app.status.dataset.canJoin,'false');
assert.equal(app.requests.length,2);
app.join.click(true);
assert.equal(app.sessions.length,2);

for (const [didLeave,result,responses] of [
  [false,'Direct local sandbox left',[204]],
  [true,'wrong native result',[204]],
  [true,'Direct local sandbox left',[409]],
  [true,'Direct local sandbox left',[425,425,425,425,425]],
]) {
  const app=make({responses});await settle();
  app.join.click(true);app.frame('ready','0');
  if (didLeave) app.leave.click(true);
  app.sessions[0].resolve(result);await settle();
  await app.tick(1000);
  for (let i=0;i<5;i++) await app.tick(100);
  assert.equal(app.status.dataset.state,'error');
  assert.equal(app.status.dataset.canJoin,'false');
  assert.ok(app.requests.length<=5);
  app.join.click(true);assert.equal(app.sessions.length,1);
}
console.log('UI VM passed: synchronous trusted native Event, exact page, first/second manual cycles, strict mature readiness, bounded pending, wrong/unsolicited/terminal errors.');
