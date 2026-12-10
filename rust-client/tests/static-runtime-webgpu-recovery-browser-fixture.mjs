import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {createServer} from 'node:http';
import {chromium} from 'playwright';
import {PNG} from 'pngjs';
const assets=new Map([
  ['/',['index.html','text/html']],
  ['/pkg/radio_rust_web.js',['pkg/radio_rust_web.js','text/javascript']],
  ['/pkg/radio_rust_web_bg.wasm',['pkg/radio_rust_web_bg.wasm','application/wasm']],
]);
let origin;
const server=createServer(async(req,res)=>{
  const asset=assets.get(new URL(req.url,origin).pathname);
  if(req.method!=='GET'||!asset)return res.writeHead(404).end();
  try{res.writeHead(200,{'content-type':asset[1]}).end(await readFile(new URL('../site/'+asset[0],import.meta.url)));}
  catch{res.destroy();}
});
await new Promise(ok=>server.listen(0,'127.0.0.1',ok));
origin='http://127.0.0.1:'+server.address().port;
const shim=`
export async function makeWebGpuRenderer(canvas,vertices,onFailure){
  const state={canvas,draws:0,disposals:0,fail:()=>onFailure('fixture WebGPU runtime loss')};
  globalThis.radioMockBackend=state;
  return {
    draw(uniform,width,height){
      if(state.disposals||!canvas.isConnected) throw Error('old callback survived');
      if(uniform.length!==20||width<=0||height<=0) throw Error('invalid draw');
      ++state.draws;
    },
    count:vertices().length/9,
    dispose(){++state.disposals;},
  };
}`;
let browser;
try{
  browser=await chromium.launch({timeout:8000,args:['--use-angle=swiftshader','--enable-unsafe-swiftshader',
    '--disable-background-networking','--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1']});
  for(const mode of ['auto','webgpu']){
    const ctx=await browser.newContext({viewport:{width:960,height:680},serviceWorkers:'block'});
    let sockets=0,loads=0;
    try{
      await ctx.route('**/*',r=>{
        const u=new URL(r.request().url());
        if(u.origin!==origin)return r.abort();
        if(u.pathname==='/webgpu.js'){++loads;return r.fulfill({contentType:'text/javascript',body:shim});}
        return assets.has(u.pathname)?r.continue():r.abort();
      });
      await ctx.routeWebSocket('**/*',r=>{++sockets;return r.close();});
      await ctx.addInitScript(()=>{
        Object.defineProperty(navigator,'gpu',{value:{requestAdapter(){}},configurable:true});
        localStorage.setItem('rise.config','{"hidpi":false,"scale":0.75,"extra":"retain"}');
      });
      const page=await ctx.newPage();
      await page.goto(origin+(mode==='auto'?'/':'/?renderer=webgpu'));
      const status=page.locator('#status'), game=page.locator('#game');
      await page.waitForFunction(()=>document.getElementById('status').dataset.renderer==='webgpu');
      assert.equal(await status.getAttribute('data-state'),'ready');
      await game.focus();
      const oldDraws=await page.evaluate(()=>{
        const owner=globalThis.radioMockBackend;
        owner.fail();owner.fail();
        return owner.draws;
      });
      if(mode==='webgpu'){
        await page.waitForFunction(()=>document.getElementById('status').dataset.state==='error');
        assert.match(await status.textContent(),/WebGPU runtime loss.*Reload/);
        assert.ok(await page.evaluate(()=>radioMockBackend.canvas===document.getElementById('game')));
      }else{
        await page.waitForFunction(()=>document.getElementById('status').dataset.renderer==='webgl2');
        assert.equal(await status.getAttribute('data-state'),'ready');
        assert.match(await status.getAttribute('data-fallback'),/runtime loss/);
        await page.waitForFunction(()=>document.activeElement===document.getElementById('game'));
        const [old,newDraws,disposed,w,px]=await page.evaluate(()=>{
          const active=document.getElementById('game');
          return [radioMockBackend.canvas.isConnected,radioMockBackend.draws,radioMockBackend.disposals,active.clientWidth,active.width];
        });
        assert.deepEqual([old,newDraws,disposed,px],[false,oldDraws,1,Math.round(w*.75)]);
        const initialFrame=Number(await game.getAttribute('data-frame'));
        await page.keyboard.down('d');
        try{await page.waitForFunction(old=>Number(document.getElementById('game').dataset.frame)>old+3,initialFrame);}
        finally{await page.keyboard.up('d');}
        const pic=PNG.sync.read(await game.screenshot({scale:'css'}));
        const colors=new Set();for(let i=0;i<pic.data.length;i+=60)colors.add(pic.data.subarray(i,i+3).toString('hex'));
        assert.ok(colors.size>=4,'recovered canvas has real rendered terrain colors');
        const id=await game.elementHandle();
        await page.evaluate(()=>radioMockBackend.fail());
        await page.waitForTimeout(180);
        assert.ok(await id.evaluate(node=>node===document.getElementById('game')),'a stale failure cannot replace the new canvas');
        assert.equal(await page.evaluate(()=>radioMockBackend.disposals),1);
      }
      assert.equal(await page.evaluate(()=>localStorage.getItem('rise.config')),'{"hidpi":false,"scale":0.75,"extra":"retain"}');
      assert.equal(loads,1);assert.equal(sockets,0);
    }finally{await ctx.close();}
  }
  console.log('Chromium mock runtime GPU loss: automatic mode paints real WebGL2 on one new canvas; forced WebGPU stops.');
}finally{
  await browser?.close();
  await new Promise(ok=>server.close(ok));
}
