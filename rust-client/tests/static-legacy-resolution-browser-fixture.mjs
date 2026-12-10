import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {createServer} from 'node:http';
import {chromium} from 'playwright';
import {PNG} from 'pngjs';

const renderer=process.argv[2]??"webgl2";
assert.ok(process.argv.length<=3&&["webgl2","webgpu","auto"].includes(renderer));
const assets=new Map([
  ['/', ['index.html','text/html']],
  ['/webgpu.js',['webgpu.js','text/javascript']],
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
await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));
origin='http://127.0.0.1:'+server.address().port;
const cases=[
  {raw:null, scale:2},
  {raw:'{"scale":0.75,"hidpi":false,"future":"unchanged"}',scale:0.75},
  {raw:'{"scale":0.6,"hidpi":true,"dynamic":true,"targetFps":120}',scale:1.2},
  {raw:'{"scale":0.71,"hidpi":"false"}',scale:2},
  {raw:'not JSON',scale:2},
];
let browser;
try{
  browser=await chromium.launch({timeout:8000,args:['--use-angle=swiftshader','--enable-unsafe-swiftshader','--ignore-gpu-blocklist',
    ...(renderer!=='webgl2'?['--enable-unsafe-webgpu','--use-webgpu-adapter=swiftshader']:[]),
    '--disable-background-networking','--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1']});
  for(const fixture of cases){
    const ctx=await browser.newContext({viewport:{width:1000,height:750},deviceScaleFactor:2,serviceWorkers:'block'});
    let dials=0;
    try{
      await ctx.routeWebSocket('**/*',wire=>{++dials;return wire.close();});
      await ctx.route('**/*',route=>{
        const url=new URL(route.request().url());
        return url.origin===origin&&assets.has(url.pathname)?route.continue():route.abort();
      });
      await ctx.addInitScript(({raw,origin})=>{
        if(location.origin!==origin||window!==top)return;
        if(raw!==null)localStorage.setItem('rise.config',raw);
        globalThis.radioResolutionWrites=0;
        for(const action of ['setItem','removeItem','clear']){
          const original=Storage.prototype[action];
          Storage.prototype[action]=function(...args){
            if(action==='clear'||args[0]==='rise.config')++globalThis.radioResolutionWrites;
            return original.apply(this,args);
          };
        }
      },{raw:fixture.raw,origin});
      const page=await ctx.newPage();
      page.setDefaultTimeout(6000);
      await page.goto(origin+(renderer==='auto'?'/?':'/?renderer='+renderer));
      const state=page.locator('#status'), canvas=page.locator('#game');
      await page.waitForFunction(()=>['ready','error'].includes(document.querySelector('#status')?.dataset.state));
      assert.equal(await state.getAttribute('data-state'),'ready',await state.textContent());
      const chosen=await state.getAttribute('data-renderer');
      if(renderer==='auto'){
        assert.ok(['webgpu','webgl2'].includes(chosen));
        if(chosen==='webgl2')assert.ok(await state.getAttribute('data-fallback'));
      }else assert.equal(chosen,renderer);
      const dimensions=()=>canvas.evaluate(c=>[c.clientWidth,c.clientHeight,c.width,c.height,Number(c.dataset.frame)]);
      const check=async()=>{
        const [w,h,px,py,frame]=await dimensions();
        assert.ok(w>100&&h>100);
        const fit=Math.min(fixture.scale,2048/w,1536/h);
        assert.deepEqual([px,py],[Math.round(w*fit),Math.round(h*fit)]);
        return frame;
      };
      const prior=await check();
      await page.setViewportSize({width:790,height:620});
      await page.waitForFunction(old=>Number(document.querySelector('#game')?.dataset.frame)>old,prior);
      await check();
      const capture=PNG.sync.read(await canvas.screenshot({scale:'css'}));
      const swatches=new Set();
      for(let i=0;i<capture.data.length;i+=44){
        const [r,g,b]=capture.data.subarray(i,i+3);
        swatches.add(r+','+g+','+b);
      }
      assert.ok(swatches.size>=4,'real '+chosen+' terrain pixels survive backing-buffer resize');
      if(fixture.raw===null){
        const video=page.locator('#radio-video'),trigger=page.locator('#radio-video-trigger');
        const selector=page.locator('#radio-resolution-scale'),hidpi=page.locator('#radio-resolution-hidpi');
        const before=await dimensions();
        await trigger.dispatchEvent('click');
        assert.ok(await video.isHidden(),'scripted click cannot open settings');
        await trigger.click();
        assert.ok(await video.isVisible());
        assert.equal(await selector.inputValue(),'1');assert.equal(await hidpi.isChecked(),true);
        await selector.selectOption('0.5');await hidpi.uncheck();
        assert.deepEqual((await dimensions()).slice(0,4),before.slice(0,4));
        await page.keyboard.press('Escape');
        assert.ok(await video.isHidden());
        await page.waitForFunction(()=>document.activeElement?.id==='radio-video-trigger');
        await trigger.click();
        assert.equal(await selector.inputValue(),'1');assert.equal(await hidpi.isChecked(),true);
        await selector.selectOption('0.75');await hidpi.uncheck();
        await page.locator('#radio-video-apply').dispatchEvent('click');
        assert.ok(await video.isVisible(),'scripted Apply cannot alter the renderer');
        assert.deepEqual((await dimensions()).slice(0,4),before.slice(0,4));
        await page.locator('#radio-video-apply').click();
        await page.waitForFunction(before=>Number(document.querySelector('#game')?.dataset.frame)>before,before[4]);
        const newSize=await dimensions();
        assert.deepEqual(newSize.slice(0,4),[before[0],before[1],Math.round(before[0]*0.75),Math.round(before[1]*0.75)]);
        await trigger.click();
        assert.equal(await selector.inputValue(),'0.75');assert.equal(await hidpi.isChecked(),false);
        await page.locator('#radio-video-cancel').click();
      }
      assert.deepEqual(await page.evaluate(()=>[localStorage.getItem('rise.config'),radioResolutionWrites]),[fixture.raw,0]);
      assert.equal(dials,0);
    }finally{await ctx.close();}
  }
  console.log('Chromium '+renderer+': typed legacy scale and HiDPI change only draw pixels; real resizes render without writes or sockets.');
}finally{
  await browser?.close();
  await new Promise(resolve=>server.close(resolve));
}
