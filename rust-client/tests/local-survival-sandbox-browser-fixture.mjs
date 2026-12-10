// Packaged Chromium Survival regression against a stock-format synthetic Direct peer.
// Install in rust-client/tests/. RADIO_SRC only allows running a staged copy before integration.
// No native backend, production endpoint, or upstream-close claim.
import assert from 'node:assert/strict';
import {once} from 'node:events';
import {createServer} from 'node:http';
import {createServer as createTlsServer} from 'node:https';
import {execFileSync} from 'node:child_process';
import {createHash,X509Certificate} from 'node:crypto';
import {mkdtemp,readFile,rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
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
const mode=modes[0]??'--hold';
assert.ok(process.argv.length<=4&&modes.length<=1&&['--hold','--early-release'].includes(mode));
const host='127.0.0.1';
const pagePath=tls?'/local-secure-survival.html':'/local-survival-sandbox.html';
const route=tls?'/local-direct-secure-survival':'/local-direct-survival-sandbox';
let pin, tlsConfig;
if(tls){
  const dir=await mkdtemp(resolve(tmpdir(),'radio-survival-'));
  try{
    execFileSync('openssl',['req','-new','-newkey','rsa:2048','-x509','-sha256','-days','1',
      '-noenc','-subj','/CN=127.0.0.1','-addext','subjectAltName=IP:127.0.0.1',
      '-addext','basicConstraints=critical,CA:FALSE','-keyout',resolve(dir,'key.pem'),
      '-out',resolve(dir,'cert.pem')],{stdio:'ignore'});
    tlsConfig={key:await readFile(resolve(dir,'key.pem')),cert:await readFile(resolve(dir,'cert.pem')),minVersion:'TLSv1.3'};
    pin=createHash('sha256').update(new X509Certificate(tlsConfig.cert).publicKey.export({format:'der',type:'spki'})).digest('base64');
  }finally{await rm(dir,{recursive:true});}
}
const wsHref=href=>href.replace(/^http/,'ws');
const quiet=Buffer.from('RadioFixture'), ordinary=Buffer.from('Radio');
const at=(x,y,z)=>{const p=Buffer.alloc(8);p.writeBigUInt64BE(BigInt(x)<<38n|BigInt(z)<<12n|BigInt(y));return p;};
const A=at(8,1,8), B=at(10,1,8);
const update=(at,state)=>Buffer.concat([Buffer.from([8]),at,Buffer.from([state])]);
const properties=Buffer.from([0x12,0,1,46,...Array(47).fill(0)]);
const near=(a,b,epsilon=.004)=>Number.isFinite(a)&&Math.abs(a-b)<=epsilon;
const degrees=n=>n*180/Math.PI;
const radians=n=>n*Math.PI/180;
const assets=new Map([
  [pagePath,'text/html'],['/local-preview.html','text/html'],
  ['/local-survival-sandbox.js','text/javascript'],['/local-creative-roundtrip.css','text/css'],
  ['/local-preview.js','text/javascript'],
  ['/pkg/radio_rust_web.js','text/javascript'],['/pkg/radio_rust_web_bg.wasm','application/wasm'],
]);
function column(){
  const blocks=Buffer.alloc(2048);
  for(let z=0;z<16;z++)blocks.writeBigUInt64BE(0x1111111111111111n,z*8);
  blocks.writeBigUInt64BE((2n<<32n)|(2n<<40n),(16+8)*8); // Two real bare-hand Dirt targets.
  const count=Buffer.alloc(4);count.writeUInt16BE(258);
  const section=Buffer.concat([count,Buffer.from([4,3,0,1,10]),blocks,Buffer.alloc(2)]);
  return Buffer.concat([Buffer.from([0x2d]),Buffer.alloc(9),
    Buffer.from([0x80|(section.length&127),section.length>>7]),section,Buffer.alloc(7)]);
}
let browser,origin,peer,wire,connections=0,fault,phase='before',closedCode;
const writes=[],samples=[],ackElapsed=[];
let stroke=null;
let loaded=0;
const last=()=>samples.at(-1);
const relay=new WebSocketServer({noServer:true,maxPayload:4096,perMessageDeflate:false});
const serveAsset=async(req,res)=>{
  if(req.socket.remoteAddress!==host||req.method!=='GET'||req.headers.host!==new URL(origin).host)
    return res.writeHead(403).end();
  if(!assets.has(req.url))return res.writeHead(404).end();
  const connect=wsHref(origin)+(req.url==='/local-preview.html'?'/local-direct-preview':route);
  const styles=req.url==='/local-preview.html'?"'unsafe-inline'":"'self'";
  const csp=`default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src ${styles}; connect-src ${origin}/pkg/radio_rust_web_bg.wasm ${connect}; base-uri 'none'; form-action 'none'; frame-ancestors 'none'`;
  try{
    const bytes=await readFile(resolve(root,'site'+req.url));
    res.writeHead(200,{'content-type':assets.get(req.url),'content-security-policy':csp}).end(bytes);
  }catch{res.writeHead(404).end();}
};
const server=tls?createTlsServer(tlsConfig,serveAsset):createServer(serveAsset);
server.on('upgrade',(req,connection,head)=>{
  if(req.url!==route||req.headers.origin!==origin||req.socket.remoteAddress!==host||
     req.headers.cookie!==undefined||req.headers.authorization!==undefined||(tls&&req.socket.getProtocol()!=='TLSv1.3')||++connections!==1){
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
        else if(bytes[0]===0x31){
          bytes=Buffer.from(bytes);assert.equal(bytes.at(-9),1);bytes[bytes.length-9]=0; // native initial GameMode.Survival
        }else if(bytes[0]===0x48){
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
        if(!stroke)return false;
        const count=writes.length-stroke.base;
        if(bytes[0]===0x29&&count===0){
          assert.deepEqual(bytes,Buffer.concat([Buffer.from([0x29,0]),stroke.target,Buffer.from([3,stroke.first])]));
          assert.ok(last().onGround&&near(Math.abs(last().yaw),180,.05));
          const {x,y,z,pitch}=last();
          const reach=(z-9)/Math.cos(radians(pitch));
          assert.ok(reach>0&&reach<=3&&near(x,stroke.targetX+.5,.30)&&near(y+1.62-reach*Math.sin(radians(pitch)),1.5,.43));
          writes.push('start'+stroke.first);return true;
        }
        if(bytes.equals(Buffer.from([0x3f,0]))&&count===1){
          writes.push('swing');return true;
        }
        if(bytes[0]===0x29&&count===2){
          assert.deepEqual(bytes,Buffer.concat([Buffer.from([0x29,2]),stroke.target,Buffer.from([3,stroke.first+1])]));
          assert.ok(stroke.ackAt!==undefined,'FINISH before stock START ACK');
          const ms=performance.now()-stroke.ackAt;
          assert.ok(ms>=750&&ms<6000,'ACK-gated 750ms actual hold, observed '+ms);
          assert.ok(last().onGround&&['x','y','z','yaw','pitch'].every(axis=>near(last()[axis],stroke.pose[axis],.02)));
          ackElapsed.push(ms);
          writes.push('finish'+(stroke.first+1));return true;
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
      try{peer.observeClose(code);closedCode=code;}catch(e){fault=e.message;}
    });
  });
});
const watchdog=setTimeout(()=>{console.error('Sandbox Chromium witness timed out');process.exit(1);},45_000);

try{
  server.listen(0,host);await once(server,'listening');
  origin=`${tls?'https':'http'}://${host}:${server.address().port}`;
  browser=await chromium.launch({timeout:6500,args:[
    '--disable-background-networking','--disable-component-update','--disable-quic','--disable-sync',
    ...(tls?['--ignore-certificate-errors-spki-list='+pin]:[]),
    `--proxy-server=${origin}`,'--proxy-bypass-list=<-loopback>;127.0.0.1',
    '--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1',
    '--use-angle=swiftshader','--enable-unsafe-swiftshader','--ignore-gpu-blocklist',
  ]});
  const context=await browser.newContext({viewport:{width:1050,height:790},serviceWorkers:'block'});
  await context.route('**/*',request=>{
    const req=request.request(),u=new URL(req.url());
    if(u.origin===origin&&req.method()==='GET'&&!u.search&&(assets.has(u.pathname)||u.pathname==='/favicon.ico'))
      return request.continue();
    fault='out-of-scope browser request';return request.abort();
  });
  const page=await context.newPage();
  page.on('pageerror',e=>fault=e.message);
  const seenSockets=[];
  page.on('websocket',ws=>seenSockets.push(ws.url()));
  await page.goto(origin+'/local-preview.html');
  const boundary=await page.evaluate(async secure=>{
    const pkg=await import('/pkg/radio_rust_web.js');await pkg.default();
    try{
      const start=secure?pkg.probe_eagler_local_secure_survival:pkg.probe_eagler_local_survival_sandbox;
      start(new MouseEvent('click'));return 'unexpected admission';
    }
    catch(error){return String(error);}
  },tls);
  assert.match(boundary,tls?/exact HTTPS loopback page/:/exact numeric loopback page/);
  assert.equal(connections,0);

  await page.goto(origin+pagePath);
  const canvas=page.locator('#game'),status=page.locator('#local-session-status'),
    join=page.locator('#local-join'),leave=page.locator('#local-leave');
  const draw=()=>canvas.evaluate(({dataset:d})=>({stage:d.survivalSandboxState,confirmed:Number(d.survivalSandboxConfirmed),
    input:d.survivalSandboxInputReady,vertices:Number(d.vertices),frame:Number(d.frame),camera:d.camera,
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
    const previous=last(),before=(await draw()).camera?.split(';')[0];
    assert.ok(before);
    const dy=Math.round(radians(target-previous.pitch)/.002);
    assert.ok(Math.abs(dy)>=6&&Math.abs(dy)<90);
    const [x,y]=await center();await page.mouse.move(x,y);await page.mouse.down({button:'middle'});
    try{await page.mouse.move(x,y+dy,{steps:4});}finally{await page.mouse.up({button:'middle'});}
    await until(()=>near(last()?.pitch,target,.65),'trusted grounded look');
    await delay(150);
    assert.equal((await draw()).camera?.split(';')[0],before,'real stationary rendered look');
    const [x0,eye,z0]=before.split(',').map(Number);
    assert.ok(near(last().x,x0,.006)&&near(last().z,z0,.006)&&near(last().y,eye-1.62,.006),
      'new raw look uses actual settled rendered feet');
  }
  assert.equal(await status.getAttribute('data-state'),'idle');
  await join.dispatchEvent('click');await click('left');await delay(100);
  assert.equal(connections,0);
  await join.click();
  await until(()=>peer?.complete&&peer.chunkAcks===1&&peer.keepAliveReplies===1,'bootstrap and signed keepalive');
  // Require stock Survival, a selected empty hand, and a current loaded draw.
  // No fake render data or direct call to the play owner on its allowed page.
  assert.deepEqual(writes,[]);
  await click('left'); // before actual ready and selected bare-hand authority
  peer.sendPlay(Buffer.from([0x26,13,0,0,0,0])); // Start waiting for native-style chunk readiness.
  peer.sendPlay(properties);peer.sendPlay(Buffer.from([0x69,0]));
  await until(async()=>{const d=await draw();
    return loaded===1&&d.stage==='ready'&&d.active==='true'&&d.vertices>0&&
      await page.locator('#status').getAttribute('data-renderer')==='webgl2';
  },'current WebGL2 bare-hand Survival input surface');
  assert.deepEqual(writes,[]);
  await walk('w',q=>q.z<=11.54);
  await look(22);
  async function hold(target,targetX,first){
    const old=await shot(),before=await draw(),pose=last(),base=writes.length;
    const [x,y]=await center();await page.mouse.move(x,y);
    await scripted();await delay(80);assert.equal(writes.length,base,'untrusted synthetic drag cannot start');
    phase='hold';stroke={target,targetX,first,base,pose};
    await page.mouse.down({button:'left'});
    let holding=true;
    try{
      await until(async()=>writes.length===base+2&&(await draw()).stage==='holding','one genuine START and swing');
      assert.deepEqual(writes.slice(base),['start'+first,'swing']);
      if(mode==='--early-release'){
        stroke.ackAt=performance.now();peer.sendPlay(Buffer.from([4,first]));
        await delay(125);await page.mouse.up({button:'left'});holding=false;
        await until(async()=>(await draw()).stage==='retired','early release retires only optional input');
        await delay(900);
        assert.equal((await draw()).confirmed,0);
        assert.deepEqual(writes.slice(base),['start'+first,'swing'],'no ABORT, FINISH or replay');
        assert.equal((await draw()).camera,before.camera);
        assert.equal(pixels(old,await shot()),0,'no speculative Dirt pixels after early release');
        stroke=null;
        phase='retired';
        await click('left');await scripted();await delay(100);
        assert.deepEqual(writes.slice(base),['start'+first,'swing']);
        assert.ok(await leave.isEnabled());assert.equal(await status.getAttribute('data-state'),'active');
        return;
      }
      if(first===1){
        await delay(860);
        assert.deepEqual(writes.slice(base),['start'+first,'swing'],'elapsed time before START ACK never counts');
        assert.equal((await draw()).confirmed,0);
      }
      stroke.ackAt=performance.now();peer.sendPlay(Buffer.from([4,first]));
      await until(async()=>writes.length===base+3&&(await draw()).stage==='pending','ACK-gated FINISH');
      if(first===1)peer.sendPlay(update(target,0));
      else peer.sendPlay(Buffer.from([4,first+1]));
      await delay(130);
      assert.equal((await draw()).confirmed,(first-1)/2,'one independent authority receipt cannot complete');
      if(first===1)peer.sendPlay(Buffer.from([4,first+1]));
      else peer.sendPlay(update(target,0));
      await until(async()=>{
        const d=await draw();
        return d.confirmed===(first+1)/2&&d.stage===(first===1?'ready':'retired')&&d.frame>before.frame;
      },'two native-format receipts and current rendered draw');
      assert.equal((await draw()).camera,before.camera);
      assert.ok(pixels(old,await shot())>=40,'actual changed authoritative foreground pixels');
      await delay(250);
      assert.deepEqual(writes.slice(base),['start'+first,'swing','finish'+(first+1)],'held old pointer never repeats');
    }finally{if(holding)await page.mouse.up({button:'left'});}
    stroke=null;phase='between';
  }
  await hold(A,8,1);
  if(mode==='--hold'){
    await walk('d',q=>q.x>=10.40);
    assert.ok(last().x<=10.79);
    await look(24);
    await hold(B,10,3);
    const afterZ=last().z;
    await walk('w',q=>q.z<=afterZ-.50);
    assert.deepEqual(writes,['start1','swing','finish2','start3','swing','finish4']);
    assert.equal(ackElapsed.length,2);
  }else assert.deepEqual(writes,['start1','swing']);
  peer.keepAlive();await until(()=>peer.keepAliveReplies===2,'fresh signed heartbeat after scoped operation');
  assert.deepEqual(seenSockets,[wsHref(origin)+route]);
  await leave.dispatchEvent('click');await delay(100);
  assert.equal(closedCode,undefined);assert.equal(await status.getAttribute('data-state'),'active');
  await leave.click();
  await until(async()=>closedCode===1000&&await status.getAttribute('data-state')==='closed','trusted normal browser-side Leave');
  assert.equal(connections,1);assert.equal(fault,undefined);
  console.log('Packaged Chromium Survival Sandbox '+mode+': stock-format synthetic receipts, local-only Leave');
}finally{
  await browser?.close();
  for(const socket of relay.clients)socket.terminate();
  await new Promise(done=>relay.close(done));
  await new Promise(done=>server.close(done));
  clearTimeout(watchdog);
}
