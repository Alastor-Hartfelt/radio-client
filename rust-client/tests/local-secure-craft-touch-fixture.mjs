// Pinned HTTPS Chromium gesture test against one synthetic, numeric-loopback peer.
import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {X509Certificate,createHash} from 'node:crypto';
import {mkdtempSync,readFileSync,rmSync} from 'node:fs';
import {createServer} from 'node:https';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {chromium} from 'playwright';
import {WebSocketServer} from 'ws';
import {createDirectInteractivePeer} from './direct-interactive-peer.mjs';
const menuId=2, media=process.argv[2]??'--touch';
assert.ok(['--touch','--desktop','--recipes','--recipes-revoked','--recipes-unrelated'].includes(media));
const advertised=media.startsWith('--recipes');
const revoked=media==='--recipes-revoked';
const unrelated=media==='--recipes-unrelated';
const chosen=revoked||unrelated ? [103] : [0xb4, 2];
const coarse=media==='--touch';
const host='127.0.0.1';
const html=advertised?'/local-secure-craft-recipes.html':'/local-secure-craft-storage.html';
const wsPath=advertised?'/local-direct-secure-craft-recipes':'/local-direct-secure-craft-storage';
const certDir=mkdtempSync(join(tmpdir(),'radio-craft-touch-'));
const key=join(certDir,'key.pem'), cert=join(certDir,'cert.pem');
execFileSync('openssl',['req','-new','-x509','-newkey','rsa:2048','-nodes','-out',cert,'-keyout',key,
  '-subj','/CN=127.0.0.1','-addext','subjectAltName=IP:127.0.0.1','-days','1'],{stdio:'ignore'});
const leaf=readFileSync(cert);
const pin=createHash('sha256').update(new X509Certificate(leaf).publicKey.export({type:'spki',format:'der'})).digest('base64');
const assets=new Map([[html,'text/html'],['/local-secure-craft-storage.js','text/javascript'],
  ['/local-secure-craft.css','text/css'],['/pkg/radio_rust_web.js','text/javascript'],
  ['/pkg/radio_rust_web_bg.wasm','application/wasm']]);
const craftingTable = [8, 2, 8];
const stockCraftingTableRaw = Buffer.from([0xbe, 0x29]);
const empty = Buffer.from([0]);
const log = count => Buffer.from([count, 0xa1, 0x01, 0, 0]);
const oak = count => Buffer.from([count, 0x3f, 0, 0]);

function pos([x, y, z]) {
  const result = Buffer.alloc(8);
  result.writeBigUInt64BE((BigInt(x) << 38n) | (BigInt(z) << 12n) | BigInt(y));
  return result;
}
function snapshot(rev, phase, container = menuId) {
  const slots = Array.from({ length: 46 }, (_, id) => {
    if (phase === 'filled' && id === 0) return oak(4);
    if (phase === 'filled' && id === 5) return log(1);
    if (id === 10) return log(phase === 'initial' ? 2 : 1);
    return empty;
  });
  return Buffer.concat([Buffer.from([0x12, container, rev, slots.length]), ...slots, phase === 'taken' ? oak(4) : empty]);
}
function terrainColumn() {
  const packed = Buffer.alloc(2048);
  for (let z = 0; z < 16; ++z) packed.writeBigUInt64BE(0x1111111111111111n, z * 8);
  packed.writeBigUInt64BE((2n << 32n) | (2n << 40n), (16 + 8) * 8);
  // Raw stock table above its stone support, stone in the alternate lane.
  packed.writeBigUInt64BE((3n << 32n) | (2n << 40n), (2 * 16 + 8) * 8);
  const counts = Buffer.alloc(4);
  counts.writeUInt16BE(260);
  const section = Buffer.concat([counts, Buffer.from([4, 4, 0, 9, 1]), stockCraftingTableRaw, packed, Buffer.alloc(2)]);
  return Buffer.concat([
    Buffer.from([0x2d]), Buffer.alloc(9), Buffer.from([0x80 | (section.length & 127), section.length >>> 7]),
    section, Buffer.alloc(7),
  ]);
}
function verifyTableUse(message) {
  assert.equal(message.length, 26, 'exact unframed Use Item On');
  assert.deepEqual(message.subarray(0, 11),
    Buffer.concat([Buffer.from([0x42, 0]), pos(craftingTable), Buffer.from([3])]),
    'main hand and exact south face of the verified table');
  for (const [i, value] of [0.5, 0.62, 1].entries())
    assert.ok(Math.abs(message.readFloatBE(11 + i * 4) - value) < 0.008, 'exact relative hit cursor');
  assert.deepEqual(message.subarray(23), Buffer.from([0, 0, 1]), 'outside both block and world border, exact first sequence');
}


function recipeBook(id, count, replace) {
  return Buffer.from([0x4a, 1, ...id, 0, 1, 4, 0xa1, 1, 5, 63, count,
    0, 0, 4, 0xe8, 2, 0, 0, 0, 0, Number(replace)]);
}

const faults=[];
let browser, session, origin, expected=false, requests=0, fills=0, allowFill=false;
const relay = new WebSocketServer({noServer:true,maxPayload:4096,perMessageDeflate:false});
const site=createServer({key:readFileSync(key),cert:leaf,minVersion:'TLSv1.3'},(req,res)=>{
  if(req.url==='/favicon.ico')return res.writeHead(204).end();
  if(req.method!=='GET'||!assets.has(req.url))return res.writeHead(404).end();
  res.writeHead(200,{'content-type':assets.get(req.url), 'content-security-policy':
    "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; connect-src 'self' "+origin.replace(/^https:/,'wss:')+"; base-uri 'none'"});
  res.end(readFileSync(new URL('../site'+req.url,import.meta.url)));
});
site.on('upgrade',(req,socket,head)=>{
  if(session||req.url!==wsPath||req.headers.origin!==origin||req.socket.remoteAddress!==host){
    faults.push('unexpected socket');socket.destroy();return;
  }
  relay.handleUpgrade(req,socket,head,ws=>{
    const peer=createDirectInteractivePeer({
      column:terrainColumn,send:bytes=>ws.send(bytes),
      validateMovement:({x,y,z})=>Math.abs(x-8.5)<.01&&Math.abs(y-1)<.002&&Math.abs(z-12)<.01,
      onPlayMessage(message){
        if (advertised && message[0] === 0x27) {
          assert.ok(allowFill && ++fills === 1, 'unauthorized or duplicate recipe fill');
          assert.deepEqual(message,Buffer.from([0x27, menuId, ...chosen, 0]), 'fill uses the current advertised ID only');
          peer.sendPlay(snapshot(2,'filled'));
          return true;
        }
        assert.ok(expected,'untrusted or repeated table action');expected=false;
        verifyTableUse(message);++requests;
        peer.sendPlay(Buffer.from([4,1]));
        peer.sendPlay(Buffer.from([0x3b,menuId,12,8,0,0]));
        peer.sendPlay(snapshot(1,'initial'));
        return true;
      },
    });
    session={peer,ws};
    ws.on('message',(bytes,binary)=>{
      try{peer.receive(bytes,binary);}
      catch(error){faults.push(String(error));ws.close(1002);}
    });
    ws.on('error',error=>faults.push(String(error)));
  });
});
const until=async(check,label,ms=4500)=>{
 const end=performance.now()+ms;
 do{
   assert.deepEqual(faults,[],label);
   if(await check())return;
   await delay(25);
 }while(performance.now()<end);
 throw Error(label);
};
try{
  await new Promise(resolve=>site.listen(0,host,resolve));
  origin='https://'+host+':'+site.address().port;
  browser=await chromium.launch({timeout:8000,args:[
    '--ignore-certificate-errors-spki-list='+pin,'--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1',
    '--disable-background-networking','--disable-component-update','--disable-quic',
    '--use-angle=swiftshader','--enable-unsafe-swiftshader','--ignore-gpu-blocklist']});
  const context=await browser.newContext({viewport:{width:820,height:870},serviceWorkers:'block',isMobile:coarse,hasTouch:coarse});
  const page=await context.newPage();
  await page.route('**/*',route=>{
    const u=new URL(route.request().url());
    if(u.origin===origin&&(assets.has(u.pathname)||u.pathname==='/favicon.ico'))return route.continue();
    faults.push('unexpected page asset');return route.abort();
  });
  page.on('pageerror',error=>faults.push(String(error)));
  await page.goto(origin+html);
  const join=page.locator('#local-join'), status=page.locator('#local-session-status'), canvas=page.locator('#game'),
    use=page.locator('#fixture-touch-use-table');
  await until(async()=>await join.isEnabled(),'prewarm');
  assert.equal(session,undefined);
  await join.click();
  await until(async()=>session?.peer.keepAliveReplies===1&&await status.getAttribute('data-state')==='active','real local frame',9000);
  const ack=session.peer.teleportAcks;
  session.peer.sendTeleport({position:[8.5,1,12],yaw:180,pitch:0});
  await until(async()=>session.peer.teleportAcks===ack+1&&
    Math.abs(Number((await canvas.getAttribute('data-camera'))?.split(',')[0])-8.5)<.001,'centered table');
  // The camera alone cannot authorize Use; the server must establish a full
  // empty selected player menu before the trusted gesture.
  session.peer.sendPlay(Buffer.concat([Buffer.from([0x12,0,1,46]),Buffer.alloc(47)]));
  session.peer.keepAlive();
  await until(()=>session.peer.keepAliveReplies===2,'authoritative empty hand fence');
  if(coarse){
    await use.scrollIntoViewIfNeeded();
    await until(async()=>await use.isEnabled(),'owned touch action ready');
    await use.dispatchEvent('pointerdown',{button:0,buttons:1,pointerType:'touch',pointerId:1});
    await use.dispatchEvent('pointerup',{button:0,buttons:0,pointerType:'touch',pointerId:1});
    assert.equal(requests,0);
    const box=await use.boundingBox();assert.ok(box&&box.width>=44&&box.height>=44);
    const cdp=await context.newCDPSession(page),x=box.x+box.width/2,y=box.y+box.height/2;
    await cdp.send('Input.dispatchTouchEvent',{type:'touchStart',touchPoints:[{x,y,id:1}]});
    await cdp.send('Input.dispatchTouchEvent',{type:'touchCancel',touchPoints:[]});
    await cdp.detach();
    assert.equal(requests,0);
    expected=true;
    await page.touchscreen.tap(x,y);
  }else{
    assert.equal(await use.count(),0);
    expected=true;
    await canvas.click({button:'right'});
  }
  const panel=page.locator('#fixture-craft'), fill=page.locator('#fixture-craft-request');
  if (advertised) {
    await until(async()=>requests===1&&await panel.count()===1,'only authorized table opens');
    const fence=async(label)=>{
      const before=session.peer.keepAliveReplies;
      session.peer.keepAlive();
      await until(()=>session.peer.keepAliveReplies===before+1,label);
    };
    session.peer.sendPlay(recipeBook([7],1,true)); // compatible item names, wrong result count
    await fence('decoy reached the client');
    assert.ok(await fill.isDisabled(),'initial full menu and legacy ID 7 never supply recipe authority');
    session.peer.sendPlay(Buffer.from([0]));
    session.peer.sendPlay(recipeBook(chosen,4,false));
    await delay(120);
    assert.ok(await fill.isDisabled(),'an incomplete bundle must not enable fill');
    session.peer.sendPlay(Buffer.from([0]));
    await fence('bundle and its follow-on keepalive were processed');
    await until(async()=>await fill.isEnabled(),'matching authoritative recipe enables fill');
    if(revoked) {
      session.peer.sendPlay(Buffer.from([0x4b,1,...chosen]));
      await fence('revocation reached the client');
      await until(async()=>await fill.isDisabled(),'removed recipe disables fill');
      const box=await fill.boundingBox(); assert.ok(box);
      await page.mouse.click(box.x+box.width/2,box.y+box.height/2);
      await fence('client remains active after denied fill');
      assert.equal(fills,0);
    } else {
      if(unrelated) {
        // The book still contains the one-plank decoy with ID 7.
        session.peer.sendPlay(Buffer.from([0x4b,1,7]));
        await fence('unrelated removal reached the client');
        assert.ok(await fill.isEnabled(),'removing the decoy must not retract the valid recipe');
      }
      allowFill=true;
      await fill.click();
      await until(async()=>fills===1&&await page.locator('#fixture-craft-pickup').isEnabled(),
        'authoritative result arrives only after the exact dynamic ID request');
    }
  } else {
    await until(async()=>requests===1&&await panel.getAttribute('data-state')==='ready',
      'one exact table action did not produce the only menu');
  }
  assert.equal(faults.length,0);
  console.log('Packaged secure craft table '+media+': one exact use, no synthetic or cancelled action.');
}finally{
  await browser?.close();
  session?.ws.terminate();
  relay.close();
  await new Promise(resolve=>site.close(resolve));
  rmSync(certDir,{recursive:true,force:true});
}
