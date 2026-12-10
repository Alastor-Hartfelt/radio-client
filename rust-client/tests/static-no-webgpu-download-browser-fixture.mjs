import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {createServer} from 'node:http';
import {chromium} from 'playwright';
const assets = new Map([
  ['/',['index.html','text/html']],
  ['/webgpu.js',['webgpu.js','text/javascript']],
  ['/pkg/radio_rust_web.js',['pkg/radio_rust_web.js','text/javascript']],
  ['/pkg/radio_rust_web_bg.wasm',['pkg/radio_rust_web_bg.wasm','application/wasm']],
]);
let origin;
const server=createServer(async (request,response)=>{
  const entry=assets.get(new URL(request.url,origin).pathname);
  if(request.method!=='GET'||!entry)return response.writeHead(404).end();
  try{response.writeHead(200,{'content-type':entry[1]}).end(await readFile(new URL('../site/'+entry[0],import.meta.url)));}
  catch{response.destroy();}
});
await new Promise(ok=>server.listen(0,'127.0.0.1',ok));
origin='http://127.0.0.1:'+server.address().port;
let browser;
try{
  browser=await chromium.launch({timeout:8000,args:['--use-angle=swiftshader','--enable-unsafe-swiftshader',
    '--disable-background-networking','--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1']});
  for(const [mode,shape] of [['auto','absent'],['auto','unusable'],['auto','throwing'],['webgpu','absent'],['webgl2','available']]){
    const ctx=await browser.newContext({serviceWorkers:'block'});
    const paths=new Set();let sockets=0;
    try{
      await ctx.route('**/*',r=>{
        const u=new URL(r.request().url());
        if(u.origin!==origin||!assets.has(u.pathname))return r.abort();
        paths.add(u.pathname);return r.continue();
      });
      await ctx.routeWebSocket('**/*',r=>{++sockets;return r.close();});
      await ctx.addInitScript(({shape})=>{
        const get=()=>{
          if(shape==='throwing')throw Error('test inaccessible context');
          if(shape==='unusable')return {};
          if(shape==='available')return {requestAdapter(){throw Error('forced WebGL2 should never probe GPU');}};
          return undefined;
        };
        Object.defineProperty(navigator,'gpu',{get,configurable:true});
      },{shape});
      const page=await ctx.newPage();
      await page.goto(origin+(mode==='auto'?'/':'/?renderer='+mode));
      const status=page.locator('#status');
      await page.waitForFunction(()=>['ready','error'].includes(document.getElementById('status')?.dataset.state),null,{timeout:6000});
      assert.deepEqual([...paths].sort(),['/','/pkg/radio_rust_web.js','/pkg/radio_rust_web_bg.wasm']);
      assert.equal(sockets,0);
      if(mode==='webgpu'){
        assert.equal(await status.getAttribute('data-state'),'error');
        assert.match(await status.textContent(),/WebGPU is unavailable/);
      }else{
        assert.equal(await status.getAttribute('data-state'),'ready');
        assert.equal(await status.getAttribute('data-renderer'),'webgl2');
        const fallback=await status.getAttribute('data-fallback');
        if(mode==='auto')assert.match(fallback,/WebGPU is unavailable/);else assert.equal(fallback,null);
        assert.ok(Number(await page.locator('#game').getAttribute('data-frame'))>0);
      }
    }finally{await ctx.close();}
  }
  console.log('Chromium static startup: unsupported GPU never fetches optional glue, forced WebGPU errors, WebGL2 paints.');
}finally{
  await browser?.close();
  await new Promise(ok=>server.close(ok));
}
