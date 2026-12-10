// Packaged Chromium: serial trusted Sandbox reopen against a stock-format synthetic local peer.
// Install in rust-client/tests/. RADIO_SRC only allows running a staged copy before integration.
// No native backend, production endpoint, or upstream-close claim.
import assert from 'node:assert/strict';
import {once} from 'node:events';
import {createServer} from 'node:http';
import {createServer as createTlsServer} from 'node:https';
import {ephemeralLoopbackTls} from './ephemeral-loopback-tls.mjs';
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
const tls=process.argv.includes('--tls');
const modes=process.argv.slice(2).filter(arg=>arg!=='--tls');
const mode=modes[0]??'--rejoin';
const mobile=mode==='--mobile-walk';
const coarseWithoutTouch=mode==='--coarse-without-touch', touchWithoutCoarse=mode==='--touch-without-coarse';
const capabilityNegative=coarseWithoutTouch||touchWithoutCoarse;
assert.ok(process.argv.length<=4&&modes.length<=1&&
  ['--rejoin','--abnormal','--unsolicited-clean','--mobile-walk','--coarse-without-touch','--touch-without-coarse'].includes(mode)&&
  (!(mobile||capabilityNegative)||tls));
const tlsFixture=tls?await ephemeralLoopbackTls():null;
const wsHref=href=>href.replace(/^http/,'ws');
let round=1,openCount=0;
const host='127.0.0.1';
const pagePath=tls?'/local-secure-sandbox.html':'/local-sandbox.html';
const route=tls?'/local-direct-secure-sandbox':'/local-direct-sandbox';
const quiet=Buffer.from('RadioFixture'), ordinary=Buffer.from('Radio');
const at=(x,y,z)=>{const p=Buffer.alloc(8);p.writeBigUInt64BE(BigInt(x)<<38n|BigInt(z)<<12n|BigInt(y));return p;};
const A=at(8,1,8), B=at(10,1,8), supportA=at(8,0,8), supportB=at(10,0,8);
const update=(at,state)=>Buffer.concat([Buffer.from([8]),at,Buffer.from([state])]);
const properties=Buffer.from([0x12,0,1,46,...Array(36).fill(0),1,1,0,0,...Array(10).fill(0)]);
const near=(a,b,epsilon=.004)=>Number.isFinite(a)&&Math.abs(a-b)<=epsilon;
const degrees=n=>n*180/Math.PI;
const radians=n=>n*Math.PI/180;
const syntheticReadyPath=tls?'/local-secure-sandbox-rejoin':'/local-sandbox-rejoin';
let firstCleanAt;
const permits=[];
const assets=new Map([
  [pagePath,'text/html'],['/local-preview.html','text/html'],
  ['/local-sandbox.js','text/javascript'],['/local-creative-roundtrip.css','text/css'],
  ['/local-preview.js','text/javascript'],
  ['/pkg/radio_rust_web.js','text/javascript'],['/pkg/radio_rust_web_bg.wasm','application/wasm'],
]);
function column(){
  const blocks=Buffer.alloc(2048);
  for(let z=0;z<16;z++)blocks.writeBigUInt64BE(0x1111111111111111n,z*8);
  blocks.writeBigUInt64BE(1n<<BigInt(round===1?32:40),(16+8)*8); // Second column retains A AIR/B STONE.
  const count=Buffer.alloc(4);count.writeUInt16BE(257);
  const section=Buffer.concat([count,Buffer.from([4,2,0,1]),blocks,Buffer.alloc(2)]);
  return Buffer.concat([Buffer.from([0x2d]),Buffer.alloc(9),
    Buffer.from([0x80|(section.length&127),section.length>>7]),section,Buffer.alloc(7)]);
}
let browser,origin,peer,wire,connections=0,fault,phase='before',closedCode;
const writes=[],samples=[];
let loaded=0;
const last=()=>samples.at(-1);
const relay=new WebSocketServer({noServer:true,maxPayload:4096,perMessageDeflate:false});
const serveAsset=async(req,res)=>{
  if(req.socket.remoteAddress!==host||req.method!=='GET'||req.headers.host!==new URL(origin).host)
    return res.writeHead(403).end();
  if(req.url===syntheticReadyPath){
    const approvedHeaders=req.headers['sec-fetch-site']==='same-origin'&&
      req.headers['sec-fetch-mode']==='same-origin'&&req.headers.referer===origin+pagePath&&
      req.headers.cookie===undefined&&req.headers.authorization===undefined;
    const code=!approvedHeaders||mode!=='--rejoin'||round!==1?409:
      firstCleanAt!==undefined&&performance.now()-firstCleanAt>=1250&&wire?.readyState===3&&permits.includes(425)?204:425;
    permits.push(code);
    return res.writeHead(code,{'cache-control':'no-store'}).end();
  }
  if(!assets.has(req.url))return res.writeHead(404).end();
  const connect=wsHref(origin)+(req.url==='/local-preview.html'?'/local-direct-preview':route);
  const readiness=syntheticReadyPath?origin+syntheticReadyPath:'';
  const styles=req.url==='/local-preview.html'?"'unsafe-inline'":"'self'";
  const csp=`default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src ${styles}; connect-src ${origin}/pkg/radio_rust_web_bg.wasm ${connect} ${readiness}; base-uri 'none'; form-action 'none'; frame-ancestors 'none'`;
  try{
    const bytes=await readFile(resolve(root,'site'+req.url));
    res.writeHead(200,{'content-type':assets.get(req.url),'content-security-policy':csp}).end(bytes);
  }catch{res.writeHead(404).end();}
};
const server=tls?createTlsServer(tlsFixture.config,serveAsset):createServer(serveAsset);
server.on('upgrade',(req,connection,head)=>{
  if(req.url!==route||req.headers.origin!==origin||req.socket.remoteAddress!==host||
     req.headers.cookie!==undefined||req.headers.authorization!==undefined||(tls&&req.socket.getProtocol()!=='TLSv1.3')||wire?.readyState===1||++connections!==round){
    fault='out-of-scope socket';connection.destroy();return;
  }
  relay.handleUpgrade(req,connection,head,socket=>{
    wire=socket;
    ++openCount;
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
        if(bytes[0]===0x29&&round===1&&phase==='break'&&writes.length===0){
          assert.deepEqual(bytes,Buffer.concat([Buffer.from([0x29,0]),A,Buffer.from([3,1])]));
          writes.push('break');return true;
        }
        if(bytes[0]===0x42&&phase==='place'&&writes.length===(round===1?2:0)){
          assert.equal(bytes.length,26);
          assert.deepEqual(bytes.subarray(0,11),Buffer.concat([Buffer.from([0x42,0]),round===1?supportB:supportA,Buffer.from([1])]));
          const {x,z,pitch}=last();
          const floorZ=z-1.62/Math.tan(radians(pitch));
          assert.ok(near(bytes.readFloatBE(11),x-(round===1?10:8),.085)&&near(bytes.readFloatBE(15),1,.001)&&
                    near(bytes.readFloatBE(19),floorZ-8,.085),'placement cursor follows the accepted look');
          assert.deepEqual([...bytes.subarray(23)],[0,0,round===1?2:1]);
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
      try{
        if(mode==='--rejoin')peer.observeClose(code);
        if(round===1&&code===1000&&mode==='--rejoin')firstCleanAt=performance.now();
        closedCode=code;
      }catch(e){fault=e.message;}
    });
  });
});
const watchdog=setTimeout(()=>{console.error('Sandbox Chromium witness timed out');process.exit(1);},45_000);

try{
  server.listen(0,host);await once(server,'listening');
  origin=`${tls?'https':'http'}://${host}:${server.address().port}`;
  browser=await chromium.launch({timeout:6500,args:[
    ...(tls?[tlsFixture.chromeFlag]:[]),
    '--disable-background-networking','--disable-component-update','--disable-quic','--disable-sync',
    `--proxy-server=${origin}`,'--proxy-bypass-list=<-loopback>;127.0.0.1',
    '--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1',
    '--use-angle=swiftshader','--enable-unsafe-swiftshader','--ignore-gpu-blocklist',
  ]});
  const context=await browser.newContext({viewport:mobile?{width:390,height:880}:{width:1050,height:790},
    hasTouch:mobile||touchWithoutCoarse,isMobile:mobile,deviceScaleFactor:mobile?2:1,serviceWorkers:'block'});
  await context.route('**/*',request=>{
    const req=request.request(),u=new URL(req.url());
    if(u.origin===origin&&req.method()==='GET'&&!u.search&&(assets.has(u.pathname)||u.pathname===syntheticReadyPath||u.pathname==='/favicon.ico'))
      return request.continue();
    fault='out-of-scope browser request';return request.abort();
  });
  if(capabilityNegative)await context.addInitScript(({coarseWithoutTouch})=>{
    const native=window.matchMedia.bind(window);
    window.matchMedia=query=>query==='(any-pointer: coarse)'
      ?{matches:coarseWithoutTouch,media:query}:native(query);
  },{coarseWithoutTouch});
  await context.addInitScript(expectedRoute=>{
    const Old=globalThis.WebSocket,sockets=[],events=[];
    globalThis.sandboxTestSockets=sockets;globalThis.sandboxTestEvents=events;
    globalThis.sandboxTestDocumentId=crypto.randomUUID();
    globalThis.WebSocket=new Proxy(Old,{construct(C,args,target){
      const socket=Reflect.construct(C,args,target);
      if(String(args[0]).endsWith(expectedRoute)){
        sockets.push(socket);events.push(['constructed',performance.now()]);
        socket.addEventListener('close',e=>{if(e.isTrusted)events.push(['closed',performance.now(),e.code,e.wasClean]);});
      }
      return socket;
    }});
  },route);
  const page=await context.newPage();
  page.on('pageerror',e=>fault=e.message);
  const seenSockets=[];
  page.on('websocket',ws=>seenSockets.push(ws.url()));
  await page.goto(origin+'/local-preview.html');
  const boundary=await page.evaluate(async secure=>{
    const pkg=await import('/pkg/radio_rust_web.js');await pkg.default();
    try{const start=secure?pkg.probe_eagler_local_secure_sandbox:pkg.probe_eagler_local_sandbox;
      start(new MouseEvent('click'));return 'unexpected admission';}
    catch(error){return String(error);}
  },tls);
  assert.match(boundary,tls?/exact HTTPS loopback page/:/exact numeric loopback page/);
  assert.equal(connections,0);

  await page.goto(origin+pagePath);
  const docId=await page.evaluate(()=>sandboxTestDocumentId);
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
  async function bootstrap(){
    await join.click();
    await until(()=>peer?.complete&&peer.chunkAcks===1&&peer.keepAliveReplies===1,'bootstrap and signed keepalive');
    assert.deepEqual(writes,[]);
    await click('right'); // before selection/inventory authority
    peer.sendPlay(Buffer.from([0x26,3,0x3f,0x80,0,0]));
    peer.sendPlay(Buffer.from([0x26,13,0,0,0,0]));
    peer.sendPlay(properties);peer.sendPlay(Buffer.from([0x69,0]));
    await until(async()=>{const d=await draw();
      return loaded===1&&d.stage==='ready'&&d.active==='true'&&d.vertices>0&&
        await page.locator('#status').getAttribute('data-renderer')==='webgl2';
    },'current WebGL2 Creative input surface');
    assert.deepEqual(writes,[]);
    assert.equal((await draw()).confirmed,0);
  }
  assert.equal(await status.getAttribute('data-state'),'idle');
  await join.dispatchEvent('click');await click('left');await delay(100);
  assert.equal(connections,0);
  await bootstrap();
  if(capabilityNegative){
    assert.deepEqual(await page.evaluate(()=>[navigator.maxTouchPoints>0,matchMedia('(any-pointer: coarse)').matches]),
      [touchWithoutCoarse,coarseWithoutTouch]);
    assert.equal(await page.locator('[data-mode="secure-creative-movement"]').count(),0);
    assert.ok(await page.locator('#local-secure-sandbox-touch').isHidden());
    await walk('w',q=>q.z<=12.05);
    assert.equal(last().onGround,true);
    assert.deepEqual(writes,[]);
    await leave.click();
    await until(async()=>closedCode===1000&&await status.getAttribute('data-state')==='cooldown','trusted browser-local Leave');
    assert.equal(connections,1);assert.equal(openCount,1);assert.equal(fault,undefined);
    console.log('Chromium secure Creative: '+mode+' keeps keyboard movement without mounting touch.');
  }else if(mobile){
    assert.deepEqual(await page.evaluate(()=>[navigator.maxTouchPoints>0,matchMedia('(any-pointer: coarse)').matches]),[true,true]);
    const panel=page.locator('[data-mode="secure-creative-movement"]');
    const buttons=panel.locator('button');
    assert.equal(await buttons.count(),4);
    assert.deepEqual(await buttons.evaluateAll(nodes=>nodes.map(node=>node.dataset.action)),['forward','back','left','right']);
    const forward=panel.locator('[data-action=forward]');
    await until(()=>forward.isEnabled(),'visible authoritative movement contacts');
    const before=await shot();
    const cdp=await context.newCDPSession(page);
    const touch=(type,points=[])=>cdp.send('Input.dispatchTouchEvent',{type,touchPoints:points});
    async function point(button,id){
      const rect=await button.boundingBox();
      assert.ok(rect&&rect.width>=44&&rect.height>=44);
      return {x:rect.x+rect.width/2,y:rect.y+rect.height/2,id};
    }
    await until(async()=>await canvas.getAttribute('data-touch-look-enabled')==='true','trusted Creative touch look ready');
    const anchor=await draw();
    const wireAtAnchor=samples.length;
    const rect=await canvas.boundingBox();
    assert.ok(rect&&rect.width>=300&&rect.height>=150);
    const x=rect.x+rect.width/2,y=rect.y+rect.height/2;
    async function drag(id,delta){
      await touch('touchStart',[{x,y,id}]);
      try {
        for(const n of [1,2,3])await touch('touchMove',[{x:x+delta*n/3,y,id}]);
      }finally{await touch('touchEnd');}
    }
    await drag(11,36);
    await until(async()=>(await draw()).camera!==anchor.camera,'trusted touch drag updates only view');
    const rotated=await draw();
    assert.equal(rotated.camera.split(';')[0],anchor.camera.split(';')[0]);
    assert.ok(rotated.frame>anchor.frame);
    assert.ok(pixels(before,await shot())>=35,'look produced real new terrain pixels');
    assert.equal(samples.length,wireAtAnchor,'drag alone cannot send optional aim or motion');
    assert.deepEqual(writes,[]);
    await drag(12,-36);
    await until(async()=>{
      const [eye,angles]=(await draw()).camera.split(';');
      const [baseEye,baseAngles]=anchor.camera.split(';');
      const [yaw,pitch]=angles.split(',').map(Number);
      const [baseYaw,basePitch]=baseAngles.split(',').map(Number);
      const delta=yaw-baseYaw;
      return eye===baseEye&&Math.abs(Math.atan2(Math.sin(delta),Math.cos(delta)))<=.002&&near(pitch,basePitch,.002);
    },'reverse touch restores original heading');
    assert.equal(samples.length,wireAtAnchor);
    const old=last();
    assert.equal((await draw()).grounded,'true');
    // This fixture may not receive a movement record until a direction is held.
    const initialZ=old?.z??12.5;
    await forward.evaluate(node=>{
      node.dispatchEvent(new PointerEvent('pointerdown',{pointerType:'touch',pointerId:19,button:0,buttons:1,bubbles:true}));
    });
    await delay(210);
    assert.deepEqual(last(),old,'synthetic touch cannot publish move');
    const p=await point(forward,1);
    await touch('touchStart',[p]);
    try{
      await until(()=>last()?.z<initialZ-.25&&last().onGround,'trusted coarse forward sends native grounded movement');
    }finally{await touch('touchCancel');}
    assert.ok(pixels(before,await shot())>=35,'real pixels change after trusted movement');
    await delay(140);
    const stopped=last();
    await delay(250);
    assert.deepEqual(last(),stopped,'trusted cancellation stops movement');
    const back=panel.locator('[data-action=back]');
    await touch('touchStart',[await point(back,2)]);
    try{await until(()=>last().z>stopped.z+.16&&last().onGround,'fresh held back moves after cancellation');}
    finally{await touch('touchEnd');}
    await delay(120);
    const after=last();
    await delay(250);
    assert.deepEqual(last(),after,'trusted release stops movement');
    await touch('touchStart',[await point(forward,3)]);
    try {
      await until(()=>last().z<after.z-.16,'new contact moves before focus changes');
      await leave.focus();
      await until(()=>forward.isDisabled(),'the real canvas blur retires the held contact');
      await delay(140);
      const atBlur=last();
      await canvas.focus();
      await until(()=>forward.isEnabled(),'safe controls rearm without an old contact');
      await delay(230);
      assert.deepEqual(last(),atBlur,'no stale held contact returns with focus');
    }finally{await touch('touchEnd');}
    assert.deepEqual(writes,[]);
    assert.equal((await draw()).confirmed,0);
    peer.keepAlive();await until(()=>peer.keepAliveReplies===2,'signed keepalive after trusted mobile input');
    await leave.click();
    await until(async()=>closedCode===1000&&await status.getAttribute('data-state')==='cooldown','trusted mobile browser-local Leave');
    assert.equal(connections,1);assert.equal(openCount,1);assert.equal(fault,undefined);
    console.log('Chromium coarse touch: TLS Creative grounded D-pad, cancel/release/blur, and visual-only look with no writes.');
  }else if(mode!=='--rejoin'){
    if(mode==='--abnormal')wire.terminate();else wire.close(1000);
    await until(async()=>closedCode!==undefined&&await status.getAttribute('data-state')==='error',
      'unsolicited/abnormal upstream cannot enable another local Join');
    await delay(1150);
    assert.ok(await join.isDisabled());assert.ok(await leave.isDisabled());
    await join.dispatchEvent('click');await delay(110);assert.equal(openCount,1);
    assert.deepEqual(writes,[]);
    console.log('Synthetic same-document Sandbox: '+mode+' remains permanently closed');
  }else{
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
  assert.deepEqual(seenSockets,[wsHref(origin)+route]);
  await leave.dispatchEvent('click');await delay(100);
  assert.equal(closedCode,undefined);assert.equal(await status.getAttribute('data-state'),'active');
  await leave.click();
  await until(async()=>closedCode===1000&&await leave.isDisabled(),'trusted first Leave');
  assert.ok(await join.isDisabled());
  await join.dispatchEvent('click');await leave.dispatchEvent('click');await delay(130);
  assert.equal(openCount,1);
  await until(async()=>await join.isEnabled()&&await status.getAttribute('data-state')==='closed','trusted second Join rearmed');
  assert.equal(openCount,1,'rearming is not automatically opening a socket');
  assert.ok(permits.includes(204));assert.ok(permits.includes(425),'pending adapter retirement observed before permission');assert.ok(permits.every(code=>code===425||code===204));
  const denied=await page.evaluate(async secure=>{
    const pkg=await import('/pkg/radio_rust_web.js');
    try{const start=secure?pkg.probe_eagler_local_secure_sandbox:pkg.probe_eagler_local_sandbox;
      start(new MouseEvent('click',{bubbles:true}));return false;}
    catch{return true;}
  },tls);
  assert.equal(denied,true,'direct synthetic binding calls cannot join');
  await join.dispatchEvent('click');await delay(120);assert.equal(openCount,1);
  const newWires=()=>page.evaluate(()=>sandboxTestEvents);
  round=2;phase='before';closedCode=undefined;loaded=0;writes.length=0;samples.length=0;peer=undefined;
  await bootstrap();
  const events=await newWires();
  assert.equal(events[0][0],'constructed');
  assert.deepEqual(events[1].slice(2),[1000,true]);
  assert.equal(events[2][0],'constructed');
  assert.ok(events[2][1]-events[1][1]>=1000);
  assert.equal(await page.evaluate(()=>sandboxTestDocumentId),docId);
  // Late scripted notifications on the retired browser WS and untrusted
  // Leave cannot affect the live replacement. No actual frame is delivered
  // on a closed transport and nothing is generated by this action.
  await page.evaluate(()=>{
    const old=sandboxTestSockets[0];
    old.dispatchEvent(new CloseEvent('close',{code:1000,wasClean:true}));
    old.dispatchEvent(new MessageEvent('message',{data:new ArrayBuffer(0)}));
  });
  await leave.dispatchEvent('click');await delay(120);
  assert.equal(await status.getAttribute('data-state'),'active');assert.deepEqual(writes,[]);
  const box=await join.boundingBox();assert.ok(box&&await join.isDisabled());
  await page.mouse.click(box.x+box.width/2,box.y+box.height/2);
  await delay(120);assert.equal(openCount,2,'extra trusted press while fresh owner active cannot overlap');
  await walk('w',q=>q.z<=12.05);
  await look(degrees(Math.atan2(1.62,last().z-8.5)));
  const oldRound2=await shot(),dRound2=await draw();
  phase='place';await click('right');
  await until(async()=>writes.length===2&&(await draw()).stage==='pending','new socket sequence 1 placement');
  peer.sendPlay(Buffer.from([4,1]));
  await delay(100);assert.equal((await draw()).confirmed,0);
  peer.sendPlay(update(A,1));
  await until(async()=>{const v=await draw();return v.confirmed===1&&v.stage==='ready'&&v.frame>dRound2.frame;},'new socket exact draw authority');
  assert.equal((await draw()).camera,dRound2.camera);
  assert.ok(pixels(oldRound2,await shot())>=40);
  await leave.click();
  await until(async()=>closedCode===1000&&await status.getAttribute('data-state')==='closed'&&await leave.isDisabled(),
    'trusted second normal browser-side Leave');
  await delay(1150);assert.ok(await join.isDisabled());assert.ok(await leave.isDisabled());
  const exhausted=await join.boundingBox();assert.ok(exhausted);
  await page.mouse.click(exhausted.x+exhausted.width/2,exhausted.y+exhausted.height/2);
  await join.dispatchEvent('click');await delay(100);
  assert.equal(connections,2);assert.equal(openCount,2);assert.equal(fault,undefined);
  assert.deepEqual(writes,['place','swing']);
  assert.deepEqual(seenSockets,Array(2).fill(wsHref(origin)+route));
  assert.equal(await page.evaluate(()=>sandboxTestDocumentId),docId);
  console.log('Packaged Chromium: same-document trusted serial owners; stale/synthetic/overlap/third Join inert');
  }
}finally{
  await browser?.close();
  for(const socket of relay.clients)socket.terminate();
  await new Promise(done=>relay.close(done));
  await new Promise(done=>server.close(done));
  clearTimeout(watchdog);
}
