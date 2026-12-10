import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {EventEmitter} from 'node:events';
import vm from 'node:vm';

const adapter=readFileSync(new URL('./serve-local-direct-survival-sandbox.mjs',import.meta.url),'utf8');
const source=adapter.slice(adapter.indexOf('const HOST'),adapter.indexOf('if (process.argv[1]'))
  .replace('import.meta.url','"file:///fake/tests/adapter.mjs"');
const settle=()=>new Promise(ok=>setImmediate(ok));
async function make() {
  const fakeTimers=new Map(), upstream=[], downstream=[];let index=0,time=0,app,handler;
  class Socket extends EventEmitter {
    static CONNECTING=0; static OPEN=1; static CLOSING=2; static CLOSED=3;
    constructor(address){super();this.readyState=Socket.CONNECTING;this.address=address;
      this.bufferedAmount=0;this.closeCalled=[];this.forced=false;upstream.push(this);}
    addEventListener(name,listener){this.on(name,(code,wasClean)=>listener({code,wasClean}));}
    close(code){this.closeCalled.push(code);this.readyState=Socket.CLOSING;}
    terminate(){this.forced=true;this.readyState=Socket.CLOSING;}
    open(){this.readyState=Socket.OPEN;this.emit('open');}
    closeEvent(code,wasClean){this.readyState=Socket.CLOSED;this.emit('close',code,wasClean);}
    send(_payload,_opts,callback){callback?.(null);}
  }
  class Relay {
    handleUpgrade(_req,_sock,_head,accepted){
      const browser=new Socket();upstream.pop();downstream.push(browser);
      browser.readyState=Socket.OPEN;
      accepted(browser);
    }
    close(){}
  }
  const ctx=vm.createContext({
    URL,Buffer,WebSocket:Socket,WebSocketServer:Relay,
    constants:{O_RDONLY:1,O_NOFOLLOW:2},
    open:async()=>({stat:async()=>({isFile:()=>true,size:1}),
      read:async(_buffer,_offset,_length,position)=>({bytesRead:position===0?1:0}),
      close:async()=>{}}),
    performance:{now:()=>time},
    setTimeout:(callback,delay)=>{fakeTimers.set(++index,{callback,at:time+delay});return index;},
    clearTimeout:id=>fakeTimers.delete(id),
    console:{log:()=>{}},process:{once:()=>{}},
    createServer:(_opts,callback)=>{
      handler=callback;app=new EventEmitter();
      app.listen=(_port,_host,callback)=>callback();
      app.address=()=>({port:22000});
      app.close=()=>{};
      return app;
    },
  });
  vm.runInContext(source+'\nthis.launch = serve;',ctx);
  await ctx.launch(['--authorize-disposable-survival-sandbox']);
  function req(route,headers={}) {
    return {url:route,method:'GET',socket:{remoteAddress:'127.0.0.1'},
      headers:{host:'127.0.0.1:22000',...headers}};
  }
  const site='http://127.0.0.1:22000';
  return {upstream,downstream,
    upgrade:({url='/local-direct-survival-sandbox',headers={}}={})=>{
      let destroyed=false;
      app.emit('upgrade',req(url,{origin:site,...headers}),{destroy:()=>{destroyed=true;}},Buffer.alloc(0));
      return destroyed;
    },
    readiness:(extra={})=>{
      let code;
      handler(req('/local-sandbox-rejoin',{'sec-fetch-site':'same-origin','sec-fetch-mode':'same-origin',
        referer:site+'/local-sandbox.html',...extra}),{writeHead:value=>{code=value;return {end:()=>{}};}});
      return code;
    },
    tick:ms=>{
      time+=ms;
      for (const [id,{callback,at}] of fakeTimers) if(at<=time){fakeTimers.delete(id);callback();}
    }};
}

const app=await make();
assert.equal(app.readiness(),404);
assert.equal(app.upgrade({url:'/local-direct-sandbox'}),true);
assert.equal(app.upgrade({headers:{cookie:'x'}}),true);
assert.equal(app.upgrade({headers:{'proxy-authorization':'x'}}),true);
assert.equal(app.upgrade({headers:{origin:'http://localhost:22000'}}),true);
assert.equal(app.upgrade(),false);
assert.equal(app.upgrade(),true);
app.upstream[0].open();
assert.equal(app.upstream[0].address,'ws://127.0.0.1:30267/');
app.downstream[0].closeEvent(1000,true);
assert.deepEqual(app.upstream[0].closeCalled,[1000]);
app.upstream[0].closeEvent(1006,false);
assert.equal(app.upgrade(),true);
for(const mode of ['upstream','expiry']){
  const x=await make();assert.equal(x.upgrade(),false);x.upstream[0].open();
  if(mode==='upstream')x.upstream[0].closeEvent(1000,true);
  else x.tick(350000);
  assert.deepEqual(x.downstream[0].closeCalled,[1011]);
  assert.equal(x.upgrade(),true);
}
await settle();
console.log('Static Survival sandbox adapter: fixed numeric upstream, sole exact upgrade, no rejoin endpoint, peer-first/expiry close != success.');
