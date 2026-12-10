// Packaged Chromium lifecycle regression against a stock-format synthetic Direct peer.
// Only Rust's sampled monotonic time is controlled. Inputs, RAF, renderer, and packets are real.
// Install in rust-client/tests/. RADIO_SRC only allows running a staged copy before integration.
// No native backend, production endpoint, or upstream-close claim.
import assert from 'node:assert/strict';
import {once} from 'node:events';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {createRequire} from 'node:module';
import {setTimeout as delay} from 'node:timers/promises';
import {resolve} from 'node:path';
import {fileURLToPath,pathToFileURL} from 'node:url';

const root=process.env.RADIO_SRC ? resolve(process.env.RADIO_SRC) : fileURLToPath(new URL('../',import.meta.url));
const require=createRequire(resolve(root,'package.json'));
const {WebSocketServer}=require('ws');
const {chromium}=require('playwright');
const {PNG}=require('pngjs');
const {createDirectInteractivePeer}=await import(pathToFileURL(resolve(root,'tests/direct-interactive-peer.mjs')));
const mode=process.argv[2]??'--absolute';
assert.ok(process.argv.length<=3&&['--absolute','--setup-expiry','--invalid-plot','--leave'].includes(mode));
const host='127.0.0.1' , pagePath='/local-sandbox.html', route='/local-direct-sandbox';
const quiet=Buffer.from('RadioFixture'), ordinary=Buffer.from('Radio');
const at=(x,y,z)=>{const p=Buffer.alloc(8);p.writeBigUInt64BE(BigInt(x)<<38n|BigInt(z)<<12n|BigInt(y));return p;};
const A=at(8,1,8), B=at(10,1,8), support=at(10,0,8);
const update=(at,state)=>Buffer.concat([Buffer.from([8]),at,Buffer.from([state])]);
const properties=Buffer.from([0x12,0,1,46,...Array(36).fill(0),1,1,0,0,...Array(10).fill(0)]);
const near=(a,b,epsilon=.004)=>Number.isFinite(a)&&Math.abs(a-b)<=epsilon;
const degrees=n=>n*180/Math.PI;
const radians=n=>n*Math.PI/180;
const assets=new Map([
  [pagePath,'text/html'],['/local-preview.html','text/html'],
  ['/local-sandbox.js','text/javascript'],['/local-creative-roundtrip.css','text/css'],
  ['/local-preview.js','text/javascript'],
  ['/pkg/radio_rust_web.js','text/javascript'],['/pkg/radio_rust_web_bg.wasm','application/wasm'],
]);
function column(){
  const blocks=Buffer.alloc(2048);
  for(let z=0;z<16;z++)blocks.writeBigUInt64BE(0x1111111111111111n,z*8);
  blocks.writeBigUInt64BE(1n<<32n,(16+8)*8); // Only the initial scripted target above the level floor.
  // Retain a drawn scene, but make one protected base cell noncanonical.
  if(mode==='--invalid-plot')blocks.writeBigUInt64BE(0x1111111111011111n,5*8);
  const count=Buffer.alloc(4);count.writeUInt16BE(mode==='--invalid-plot'?256:257);
  const section=Buffer.concat([count,Buffer.from([4,2,0,1]),blocks,Buffer.alloc(2)]);
  return Buffer.concat([Buffer.from([0x2d]),Buffer.alloc(9),
    Buffer.from([0x80|(section.length&127),section.length>>7]),section,Buffer.alloc(7)]);
}
let browser,origin,peer,wire,connections=0,fault,phase='before',closedCode;
const writes=[],samples=[];
let loaded=0,returnFromTest=false;
const last=()=>samples.at(-1);
const relay=new WebSocketServer({noServer:true,maxPayload:4096,perMessageDeflate:false});
const server=createServer(async(req,res)=>{
  if(req.socket.remoteAddress!==host||req.method!=='GET'||req.headers.host!==new URL(origin).host)
    return res.writeHead(403).end();
  if(req.url==='/local-sandbox-rejoin'){
    // This one-session peer models only readiness after its observed local close.
    const allowed=req.headers.referer===origin+pagePath && req.headers['sec-fetch-site']==='same-origin';
    return res.writeHead(allowed?(closedCode===1000?204:425):403).end();
  }
  if(!assets.has(req.url))return res.writeHead(404).end();
  const connect=origin.replace('http:','ws:')+(req.url==='/local-preview.html'?'/local-direct-preview':route);
  const styles=req.url==='/local-preview.html'?"'unsafe-inline'":"'self'";
  const readiness=req.url===pagePath?' '+origin+'/local-sandbox-rejoin':'';
  const csp=`default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src ${styles}; connect-src ${origin}/pkg/radio_rust_web_bg.wasm ${connect}${readiness}; base-uri 'none'; form-action 'none'; frame-ancestors 'none'`;
  try{
    const bytes=await readFile(resolve(root,'site'+req.url));
    res.writeHead(200,{'content-type':assets.get(req.url),'content-security-policy':csp}).end(bytes);
  }catch{res.writeHead(404).end();}
});
server.on('upgrade',(req,connection,head)=>{
  if(req.url!==route||req.headers.origin!==origin||req.socket.remoteAddress!==host||
     req.headers.cookie!==undefined||req.headers.authorization!==undefined||++connections!==1){
    fault='out-of-scope socket';connection.destroy();return;
  }
  relay.handleUpgrade(req,connection,head,socket=>{
    wire=socket;
    peer=createDirectInteractivePeer({
      column,
      validateMovement(q){
        const previous=last();
        const moved=previous&&(!near(q.x,previous.x)||!near(q.z,previous.z));
        const valid=near(q.y,1)&&q.x>=7&&q.x<=12&&q.z>=9.5&&q.z<=12.51&&(!moved||q.onGround);
        if(valid)samples.push(q);
        return valid;
      },
      send(bytes){
        if(peer.trace.length===2&&bytes[0]===5)
          bytes=Buffer.concat([Buffer.from([5,quiet.length]),quiet,bytes.subarray(7)]);
        else if(bytes[0]===0x48){
          bytes=Buffer.from(bytes);bytes.writeDoubleBE(8.5,3);bytes.writeDoubleBE(12.5,19);
          bytes.writeFloatBE(18,55);
        }
        socket.send(bytes);
      },
      onPlayMessage(bytes){
        if(bytes.length===1&&bytes[0]===0x2c){assert.equal(++loaded,1);return true;}
        if(bytes[0]===0x20){
          assert.equal(bytes.length,10);const q=last();assert.ok(q);
          const yaw=bytes.readFloatBE(1),pitch=bytes.readFloatBE(5);
          assert.ok(Number.isFinite(yaw)&&Number.isFinite(pitch)&&(bytes[9]&~3)===0);
          samples.push({...q,yaw,pitch});return true;
        }
        if(bytes[0]===0x29&&phase==='break'&&writes.length===0){
          assert.deepEqual(bytes,Buffer.concat([Buffer.from([0x29,0]),A,Buffer.from([3,1])]));
          writes.push('break');return true;
        }
        if(bytes[0]===0x42&&phase==='place'&&writes.length===2){
          assert.equal(bytes.length,26);
          assert.deepEqual(bytes.subarray(0,11),Buffer.concat([Buffer.from([0x42,0]),support,Buffer.from([1])]));
          const {x,z,pitch}=last();
          const floorZ=z-1.62/Math.tan(radians(pitch));
          assert.ok(near(bytes.readFloatBE(11),x-10,.085)&&near(bytes.readFloatBE(15),1,.001)&&
                    near(bytes.readFloatBE(19),floorZ-8,.085),'placement cursor follows the accepted look');
          assert.deepEqual([...bytes.subarray(23)],[0,0,2]);
          writes.push('place');return true;
        }
        if(bytes.equals(Buffer.from([0x3f,0]))&&(writes.length===1||writes.length===3)){
          writes.push('swing');return true;
        }
        return false;
      },
    });
    wire.on('message',(bytes,binary)=>{
      try{
        const n=peer.trace.length;
        if(n===0){
          assert.deepEqual(bytes.subarray(-quiet.length-2),Buffer.concat([Buffer.from([0,quiet.length]),quiet]));
          bytes=Buffer.concat([bytes.subarray(0,-quiet.length-1),Buffer.from([ordinary.length]),ordinary]);
        }else if(n===1){
          assert.deepEqual(bytes,Buffer.concat([Buffer.from([4,quiet.length]),quiet,Buffer.alloc(6)]));
          bytes=Buffer.concat([Buffer.from([4,ordinary.length]),ordinary,Buffer.alloc(6)]);
        }else if(n===8&&bytes[0]===0x1f){
          assert.deepEqual([1,9,17].map(i=>bytes.readDoubleBE(i)),[8.5,1,12.5]);
          assert.equal(bytes.readFloatBE(29),18);
          bytes=Buffer.from(bytes);bytes.writeDoubleBE(8,1);bytes.writeDoubleBE(12,17);bytes.writeFloatBE(0,29);
        }
        peer.receive(bytes,binary);
      }catch(e){fault=e.message;socket.close(1002);}
    });
    wire.on('close',code=>{
      try {
        if(mode==='--leave')peer.observeClose(code);
        closedCode=code;
      } catch(e){fault=e.message;}
    });
  });
});
const watchdog=setTimeout(()=>{console.error('Sandbox Chromium witness timed out');process.exit(1);},45_000);

try{
  server.listen(0,host);await once(server,'listening');
  origin=`http://${host}:${server.address().port}`;
  browser=await chromium.launch({timeout:6500,args:[
    '--disable-background-networking','--disable-component-update','--disable-quic','--disable-sync',
    `--proxy-server=${origin}`,'--proxy-bypass-list=<-loopback>;127.0.0.1',
    '--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1',
    '--use-angle=swiftshader','--enable-unsafe-swiftshader','--ignore-gpu-blocklist',
  ]});
  const context=await browser.newContext({viewport:{width:1050,height:790},serviceWorkers:'block'});
  await context.route('**/*',request=>{
    const req=request.request(),u=new URL(req.url());
    if(u.origin===origin&&req.method()==='GET'&&!u.search&&(assets.has(u.pathname)||u.pathname==='/favicon.ico'||u.pathname==='/local-sandbox-rejoin'))
      return request.continue();
    fault='out-of-scope browser request';return request.abort();
  });
  await context.addInitScript(()=>{
    const schedule=globalThis.setTimeout.bind(globalThis);
    const base=100_000;
    let elapsed=0;
    const captured=[];
    Object.defineProperty(performance,'now',{value:()=>base+elapsed});
    globalThis.setTimeout=(fn,ms,...args)=>{
      // Capture fixture timers and keep their actual call sites. RAF and all
      // short browser timers continue normally. Near-deadline rescheduling
      // is exercised on a stage where all app/network callbacks are quiet.
      if(typeof fn==='function')captured.push({ms,elapsed,callback:()=>fn(...args)});
      return schedule(fn,ms,...args);
    };
    Object.defineProperty(globalThis,'sandboxTestClock',{value:{
      snapshot:()=>captured.map(({ms,elapsed})=>[ms,elapsed]).filter(([ms])=>ms>=1000),
      set(at){if(at<elapsed)throw Error('nonmonotonic test clock');elapsed=at;},
      fire(ms,at){
        const matches=captured.filter(item=>item.ms===ms&&item.elapsed===at);
        if(matches.length!==1)throw Error('missing or duplicate expected production timer');
        matches[0].callback();
      },
    }});
  });
  const page=await context.newPage();
  page.on('pageerror',e=>fault=e.message);
  const seenSockets=[];
  page.on('websocket',ws=>seenSockets.push(ws.url()));
  await page.goto(origin+'/local-preview.html');
  const boundary=await page.evaluate(async()=>{
    const pkg=await import('/pkg/radio_rust_web.js');await pkg.default();
    try{pkg.probe_eagler_local_sandbox();return 'unexpected admission';}
    catch(error){return String(error);}
  });
  assert.match(boundary,/exact numeric loopback page/);
  assert.equal(connections,0);

  await page.goto(origin+pagePath);
  const canvas=page.locator('#game'),status=page.locator('#local-session-status'),
    join=page.locator('#local-join'),leave=page.locator('#local-leave');
  const draw=()=>canvas.evaluate(({dataset:d})=>({stage:d.sandboxState,confirmed:Number(d.sandboxConfirmed),
    input:d.sandboxInputReady,vertices:Number(d.vertices),frame:Number(d.frame),camera:d.camera,
    active:d.fixtureRenderActive,grounded:d.grounded}));
  const shot=async()=>PNG.sync.read(await canvas.screenshot({timeout:4500,scale:'css'}));
  const pixels=(a,b)=>{
    assert.deepEqual([a.width,a.height],[b.width,b.height]);let count=0;
    for(let i=0;i<a.data.length;i+=4)if([0,1,2].some(j=>Math.abs(a.data[i+j]-b.data[i+j])>=14))++count;
    return count;
  };
  async function until(check,label,ms=5000){
    const end=performance.now()+ms;
    do{
      if(fault)throw Error(fault);
      if(await check())return;
      await delay(24);
    }while(performance.now()<end);
    throw Error(label+' '+JSON.stringify({phase,writes,last:last(),loaded,draw:await draw()}));
  }
  const center=async()=>{
    const box=await canvas.boundingBox();assert.ok(box&&box.width>300&&box.height>160);
    return [box.x+box.width/2,box.y+box.height/2];
  };
  const click=async button=>page.mouse.click(...await center(),{button});
  const scripted=async()=>canvas.evaluate(node=>{
    node.dispatchEvent(new PointerEvent('pointerdown',{pointerType:'mouse',isPrimary:true,pointerId:1,button:0,buttons:1,bubbles:true}));
    node.dispatchEvent(new PointerEvent('pointerup',{pointerType:'mouse',isPrimary:true,pointerId:1,button:0,buttons:0,bubbles:true}));
    node.dispatchEvent(new MouseEvent('click',{button:0,bubbles:true}));
  });
  async function walk(key,predicate){
    await canvas.focus();
    await until(async()=>{const d=await draw();return d.grounded==='true'&&d.input==='true';},'fresh grounded input');
    await page.keyboard.down(key);
    try{await until(()=>last()&&predicate(last()),'trusted '+key+' motion');}
    finally{await page.keyboard.up(key);}
    await delay(300);
  }
  async function look(target){
    const previous=last(),dy=Math.round(radians(target-previous.pitch)/.002);
    assert.ok(Math.abs(dy)>=6&&Math.abs(dy)<90);
    const [x,y]=await center();await page.mouse.move(x,y);await page.mouse.down({button:'middle'});
    try{await page.mouse.move(x,y+dy,{steps:4});}finally{await page.mouse.up({button:'middle'});}
    await until(()=>near(last()?.pitch,target,.65),'trusted grounded look');
    // An already-sent final walking step (0.0835) may be published with the first look.
    assert.ok(near(last().x,previous.x,.09)&&near(last().z,previous.z,.09), JSON.stringify({previous,current:last()}));
    await delay(300);
  }
  assert.equal(await status.getAttribute('data-state'),'idle');
  await join.dispatchEvent('click');await click('left');await delay(100);
  assert.equal(connections,0);
  await join.click();
  await until(()=>peer?.complete&&peer.chunkAcks===1&&peer.keepAliveReplies===1,'bootstrap and signed keepalive');
  // Admitted lane is stock Creative, selected plain stone, and a current loaded draw.
  // No fake render data or direct call to the play owner on its allowed page.
  assert.deepEqual(writes,[]);
  assert.deepEqual(await page.evaluate(()=>sandboxTestClock.snapshot()),[[15_000,0]]);
  await click('right'); // before selection/inventory authority
  if(mode==='--setup-expiry'||mode==='--invalid-plot'){
    if(mode==='--invalid-plot'){
      peer.sendPlay(Buffer.from([0x26,3,0x3f,0x80,0,0]));
      peer.sendPlay(Buffer.from([0x26,13,0,0,0,0]));
      peer.sendPlay(properties);peer.sendPlay(Buffer.from([0x69,0]));
      await until(async()=>loaded===1&&(await draw()).vertices>0&&
        await page.locator('#status').getAttribute('data-renderer')==='webgl2',
      'noncanonical plot must truly render before setup failure');
    }
    // Keep a real responsive peer and a partial scene: no approved native
    // Loaded+Creative+inventory frame has appeared before the setup boundary.
    const before=samples.length;
    await canvas.focus();await page.keyboard.down('w');await delay(110);
    await page.keyboard.up('w');await scripted();
    assert.equal(samples.length,before);assert.deepEqual(writes,[]);assert.equal(loaded,mode==='--invalid-plot'?1:0);
    await page.evaluate(()=>sandboxTestClock.set(14_999));
    await delay(125);
    assert.notEqual(await status.getAttribute('data-state'),'error');assert.notEqual((await draw()).input,'true');assert.equal(closedCode,undefined);
    await page.evaluate(()=>{sandboxTestClock.set(15_000);sandboxTestClock.fire(15_000,0);});
    await until(async()=>closedCode!==undefined&&await status.getAttribute('data-state')==='error',
      'no approved draw must expire at original setup deadline');
    assert.equal(samples.length,before);assert.deepEqual(writes,[]);assert.equal(connections,1);
    console.log('Sandbox virtual setup deadline: no approved draw, no grounded input or optional gameplay writes.');
    returnFromTest=true;
  }
  if(!returnFromTest){
  peer.sendPlay(Buffer.from([0x26,3,0x3f,0x80,0,0])); // Creative gamemode stock Game Event.
  peer.sendPlay(Buffer.from([0x26,13,0,0,0,0])); // Start waiting for native-style chunk readiness.
  peer.sendPlay(properties);peer.sendPlay(Buffer.from([0x69,0]));
  await until(async()=>{const d=await draw();
    return loaded===1&&d.stage==='ready'&&d.active==='true'&&d.vertices>0&&
      await page.locator('#status').getAttribute('data-renderer')==='webgl2';
  },'current WebGL2 Creative input surface');
  assert.deepEqual(writes,[]);
  await page.evaluate(()=>{sandboxTestClock.set(15_000);sandboxTestClock.fire(15_000,0);});
  assert.deepEqual(await page.evaluate(()=>sandboxTestClock.snapshot()),[[15_000,0],[325_000,15_000]]);
  assert.equal(await status.getAttribute('data-state'),'active');
  await walk('w',q=>q.z<=12.05);
  await look(22);
  const oldA=await shot(),drawA=await draw();
  await scripted();await delay(110);assert.deepEqual(writes,[]);
  phase='break';await click('left');
  await until(async()=>writes.length===2&&(await draw()).stage==='pending','one trusted break and swing');
  await click('left');await click('right');await scripted();
  peer.sendPlay(update(A,0));await delay(120);
  assert.equal((await draw()).stage,'pending');assert.equal((await draw()).confirmed,0);
  assert.deepEqual(writes,['break','swing']);
  peer.sendPlay(Buffer.from([4,1]));
  await until(async()=>{const d=await draw();return d.confirmed===1&&d.stage==='ready'&&d.frame>drawA.frame;},'paired break authority and current draw');
  assert.equal((await draw()).camera,drawA.camera);
  assert.ok(pixels(oldA,await shot())>=40,'real changed break pixels');

  await page.evaluate(()=>sandboxTestClock.set(300_000));
  await walk('d',q=>q.x>=10.40);
  assert.ok(last().x<=10.78);
  await look(degrees(Math.atan2(1.62,last().z-8.5)));
  const oldB=await shot(),drawB=await draw();
  phase='place';await click('right');
  await until(async()=>writes.length===4&&(await draw()).stage==='pending','one trusted placement and swing');
  await click('right');await click('left');
  peer.sendPlay(Buffer.from([4,2]));await delay(120);
  assert.equal((await draw()).stage,'pending');assert.equal((await draw()).confirmed,1);
  assert.deepEqual(writes,['break','swing','place','swing']);
  peer.sendPlay(update(B,1));
  await until(async()=>{const d=await draw();return d.confirmed===2&&d.stage==='ready'&&d.frame>drawB.frame;},'paired placement authority and current draw');
  assert.equal((await draw()).camera,drawB.camera);
  assert.ok(pixels(oldB,await shot())>=40,'real changed placement pixels');
  const afterZ=last().z;
  await walk('w',q=>q.z<=afterZ-.55);
  peer.keepAlive();await until(()=>peer.keepAliveReplies===2,'signed heartbeat after both edits');
  assert.deepEqual(writes,['break','swing','place','swing']);
  assert.deepEqual(seenSockets,[origin.replace('http:','ws:')+route]);
  await leave.dispatchEvent('click');await delay(100);
  assert.equal(closedCode,undefined);assert.equal(await status.getAttribute('data-state'),'active');
  if(mode==='--leave'){
    await leave.click();
    await until(async()=>closedCode===1000&&await status.getAttribute('data-state')==='cooldown','trusted browser-local Leave before readiness');
    // The virtual monotonic clock must explicitly advance through the new UI cooldown.
    await page.evaluate(()=>sandboxTestClock.set(301_100));
    await until(async()=>await status.getAttribute('data-state')==='closed'&&await join.isEnabled(),'ready after independently closed local socket');
  }else{
    await page.evaluate(()=>sandboxTestClock.set(339_999));
    await delay(120);
    assert.equal(closedCode,undefined);
    assert.equal(await status.getAttribute('data-state'),'active','clock must remain active through t=339999');
    const count=samples.length;
    await page.evaluate(()=>{sandboxTestClock.set(340_000);sandboxTestClock.fire(325_000,15_000);});
    await until(async()=>closedCode!==undefined&&await status.getAttribute('data-state')==='error',
      'absolute deadline was renewed, or expiration mislabeled as voluntary Leave');
    assert.deepEqual(await page.evaluate(()=>sandboxTestClock.snapshot()),[[15_000,0],[325_000,15_000]]);
    await scripted();await delay(100);assert.equal(samples.length,count);
    assert.deepEqual(writes,['break','swing','place','swing']);
  }
  assert.equal(connections,1);assert.equal(fault,undefined);
  console.log('Sandbox virtual lifecycle: stale setup callback harmless, trusted late movement and second edit, '+mode+' separate from upstream.');
  }
}finally{
  await browser?.close();
  for(const socket of relay.clients)socket.terminate();
  await new Promise(done=>relay.close(done));
  await new Promise(done=>server.close(done));
  clearTimeout(watchdog);
}
