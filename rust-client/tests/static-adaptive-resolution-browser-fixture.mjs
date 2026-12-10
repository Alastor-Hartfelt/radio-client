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
  {name:'real adaptive',raw:'{"scale":1,"hidpi":false,"dynamic":true,"targetFps":50,"future":"preserve"}',enabled:true},
  {name:'disabled adaptive',raw:'{"scale":1,"hidpi":false,"dynamic":"true","targetFps":50}',enabled:false},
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
        // Slow the arrival of real frame callbacks but never forge a time
        // or a draw. Chromium still hands Rust each real monotonic timestamp.
        const raf=window.requestAnimationFrame.bind(window);
        const cancel=window.cancelAnimationFrame.bind(window);
        const pending=new Map();
        let next=0, last=-Infinity;
        window.requestAnimationFrame=callback=>{
          const ticket=++next;
          function tick(now) {
            if(now-last<40){pending.set(ticket,raf(tick));return;}
            pending.delete(ticket);last=now;callback(now);
          }
          pending.set(ticket,raf(tick));return ticket;
        };
        window.cancelAnimationFrame=ticket=>{
          const id=pending.get(ticket);
          if(id!==undefined){pending.delete(ticket);cancel(id);}
        };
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
      await page.waitForFunction(()=>['ready','error'].includes(document.querySelector('#status')?.dataset.state),null,{polling:100});
      assert.equal(await state.getAttribute('data-state'),'ready',await state.textContent());
      const chosen=await state.getAttribute('data-renderer');
      if(renderer==='auto'){
        assert.ok(['webgpu','webgl2'].includes(chosen));
        if(chosen==='webgl2')assert.ok(await state.getAttribute('data-fallback'));
      }else assert.equal(chosen,renderer);
      const dimensions=()=>canvas.evaluate(c=>[c.clientWidth,c.clientHeight,c.width,c.height,Number(c.dataset.frame)]);
      const [cw,ch,pw,ph,frame]=await dimensions();
      assert.deepEqual([pw,ph],[cw,ch],fixture.name);
      await page.waitForTimeout(2300);
      assert.deepEqual((await dimensions()).slice(0,4),[cw,ch,cw,ch],
        'idle callbacks never request a scale change');
      assert.equal(Number(await canvas.getAttribute('data-frame')),frame);
      await canvas.focus();
      await page.keyboard.down('d');
      try{
        if(fixture.enabled){
          await page.waitForFunction(w=>document.querySelector('#game').width!==w,cw,{timeout:7500,polling:65});
          const [x,y,w,h,after]=await dimensions();
          assert.deepEqual([x,y,w,h],[cw,ch,Math.round(cw*0.85),Math.round(ch*0.85)]);
          assert.ok(after>frame+20,'real draw work precedes first change');
        }else{
          await page.waitForTimeout(2600);
          const now=await dimensions();
          assert.deepEqual(now.slice(0,4),[cw,ch,cw,ch]);
          assert.ok(now[4]>frame+20,'same real motion does not adjust an off setting');
        }
      }finally{await page.keyboard.up('d');}
      const settled=await dimensions();
      await page.waitForTimeout(2200);
      assert.deepEqual((await dimensions()).slice(0,4),settled.slice(0,4),'no more idle transitions');
      const image=PNG.sync.read(await canvas.screenshot({scale:'css'}));
      const colors=new Set();
      for(let i=0;i<image.data.length;i+=88){
        const [r,g,b]=image.data.subarray(i,i+3); colors.add(`${r},${g},${b}`);
      }
      assert.ok(colors.size>=4,'real terrain pixels after adaptive movement');
      assert.deepEqual(await page.evaluate(()=>[localStorage.getItem('rise.config'),radioResolutionWrites]),[fixture.raw,0]);
      assert.equal(dials,0);
    }finally{await ctx.close();}
  }
  console.log('Chromium '+renderer+': real delayed motion draws lowered opted-in resolution once; idle and malformed opt-in stayed fixed.');
}finally{
  await browser?.close();
  await new Promise(resolve=>server.close(resolve));
}
