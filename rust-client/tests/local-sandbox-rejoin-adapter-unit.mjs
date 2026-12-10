import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {EventEmitter} from 'node:events';
import vm from 'node:vm';

const adapter=readFileSync(new URL('./serve-local-direct-sandbox.mjs',import.meta.url),'utf8');
const source=adapter.slice(adapter.indexOf('const HOST'),adapter.indexOf('if (process.argv[1]'))
  .replace('import.meta.url','"file:///fake/tests/adapter.mjs"');
const settle=()=>new Promise(ok=>setImmediate(ok));
async function make(secure=false) {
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
  const createServer=(_opts,callback)=>{
    handler=callback;app=new EventEmitter();
    app.listen=(_port,_host,callback)=>callback();
    app.address=()=>({port:22000});
    app.close=()=>{};
    return app;
  };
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
    createServer,
    createTlsServer:(opts,callback)=>{
      assert.deepEqual([opts.minVersion,opts.key,opts.cert],['TLSv1.3','key','cert']);
      return createServer(opts,callback);
    },
  });
  vm.runInContext(source+'\nthis.launch = serve;',ctx);
  await ctx.launch([secure?'--authorize-disposable-secure-sandbox':'--authorize-disposable-sandbox'],
    secure?{key:'key',cert:'cert'}:null);
  function req(route,headers={},protocol="TLSv1.3") {
    return {url:route,method:'GET',socket:{remoteAddress:'127.0.0.1',getProtocol:()=>protocol},
      headers:{host:'127.0.0.1:22000',...headers}};
  }
  const site=(secure?'https':'http')+'://127.0.0.1:22000';
  const route=secure?'/local-direct-secure-sandbox':'/local-direct-sandbox';
  const readiness=secure?'/local-secure-sandbox-rejoin':'/local-sandbox-rejoin';
  const page=secure?'/local-secure-sandbox.html':'/local-sandbox.html';
  return {upstream,downstream,
    upgrade:({url=route,headers={},protocol}={})=>{
      let destroyed=false;
      app.emit('upgrade',req(url,{origin:site,...headers},protocol),{destroy:()=>{destroyed=true;}},Buffer.alloc(0));
      return destroyed;
    },
    readiness:(extra={})=>{
      let code;
      handler(req(readiness,{'sec-fetch-site':'same-origin','sec-fetch-mode':'same-origin',
        referer:site+page,...extra}),{writeHead:value=>{code=value;return {end:()=>{}};}});
      return code;
    },
    tick:ms=>{
      time+=ms;
      for (const [id,{callback,at}] of fakeTimers) if(at<=time){fakeTimers.delete(id);callback();}
    }};
}
const tls=await make(true);
assert.equal(tls.upgrade({protocol:'TLSv1.2'}),true);
assert.equal(tls.upgrade({url:'/local-direct-sandbox'}),true);
assert.equal(tls.upgrade({url:'/local-direct-secure-survival'}),true);
assert.equal(tls.readiness({referer:'https://127.0.0.1:22000/local-sandbox.html'}),403);
assert.equal(tls.readiness(),409);
assert.equal(tls.upgrade(),false);
tls.upstream[0].open();
tls.downstream[0].closeEvent(1000,true);
assert.equal(tls.readiness(),425);
tls.upstream[0].closeEvent(1006,false);
tls.tick(999);assert.equal(tls.readiness(),425);
tls.tick(1);assert.equal(tls.readiness(),204);
assert.equal(tls.upgrade(),false);
assert.equal(tls.upgrade(),true);

const app=await make();
assert.equal(app.readiness(),409);
assert.equal(app.readiness({referer:'other'}),403);
assert.equal(app.readiness({'proxy-authorization':'bad'}),403);
assert.equal(app.upgrade({headers:{cookie:'x'}}),true);
assert.equal(app.upgrade({headers:{origin:'http://localhost:22000'}}),true);
assert.equal(app.upgrade(),false); // first fresh
assert.equal(app.upstream[0].address,'ws://127.0.0.1:30267/');
app.upstream[0].open();
assert.equal(app.readiness(),425);
assert.equal(app.upgrade(),true); // active overlap
app.downstream[0].closeEvent(1000,true);
assert.deepEqual(app.upstream[0].closeCalled,[1000]);
assert.equal(app.readiness(),425); // actual upstream has not closed
assert.equal(app.upgrade(),true);
app.upstream[0].closeEvent(1006,false);
app.tick(999);
assert.equal(app.readiness(),425);
assert.equal(app.upgrade(),true);
app.tick(1);
assert.equal(app.readiness(),204);
assert.equal(app.upgrade(),false); // new scope with second socket
assert.equal(app.upgrade(),true);
assert.equal(app.readiness(),409);
app.upstream[1].open();
app.downstream[1].closeEvent(1000,true);
app.upstream[1].closeEvent(1000,true);
app.tick(1100);
assert.equal(app.readiness(),409);
assert.equal(app.upgrade(),true);

for(const shape of ['peer-first','browser-unclean','forced','upstream-other','upstream-error','absolute']) {
  const app=await make();
  assert.equal(app.upgrade(),false);
  const [peer]=app.upstream, [browser]=app.downstream;
  peer.open();
  if (shape==='peer-first') {
    peer.closeEvent(1000,true);
    assert.deepEqual(browser.closeCalled,[1011]);
    browser.closeEvent(1000,true);
  } else if (shape==='browser-unclean') {
    browser.closeEvent(1000,false);
    peer.closeEvent(1006,false);
  } else if (shape==='absolute') {
    app.tick(350000);
    assert.deepEqual(browser.closeCalled,[1011]);
    browser.closeEvent(1000,true);
    peer.closeEvent(1006,false);
  } else {
    browser.closeEvent(1000,true);
    if(shape==='forced') {
      app.tick(500);
      assert.equal(peer.forced,true);
      assert.equal(app.upgrade(),true); // not yet actual close
    } else if (shape==='upstream-error') peer.emit('error',new Error('fake'));
    peer.closeEvent(shape==='upstream-other'?1008:1006,false);
  }
  app.tick(1200);
  assert.equal(app.readiness(),409,shape);
  assert.equal(app.upgrade(),true,shape);
}
await settle();
console.log('Adapter VM passed: fixed numeric upstream, quality and complete retirement, monotonic cooldown, authenticated-shaped readiness and permanent failure/limit gates.');
