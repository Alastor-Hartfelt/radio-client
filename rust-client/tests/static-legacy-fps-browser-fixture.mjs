import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {createServer} from 'node:http';
import {chromium} from 'playwright';

const assets = new Map([
  ['/', ['index.html','text/html']],
  ['/pkg/radio_rust_web.js', ['pkg/radio_rust_web.js','text/javascript']],
  ['/pkg/radio_rust_web_bg.wasm', ['pkg/radio_rust_web_bg.wasm','application/wasm']],
]);
const http = createServer(async (request,response) => {
  const entry=assets.get(new URL(request.url,'http://127.0.0.1').pathname);
  if (request.method !== 'GET' || !entry) return response.writeHead(404).end();
  try {
    const bytes=await readFile(new URL('../site/'+entry[0],import.meta.url));
    response.writeHead(200,{'content-type':entry[1],'x-content-type-options':'nosniff'}).end(bytes);
  } catch { response.writeHead(500).end(); }
});
await new Promise(resolve=>http.listen(0,'127.0.0.1',resolve));
const origin='http://127.0.0.1:'+http.address().port;
const cases=[
  {name:'no record',raw:null,visible:true,corner:'left',sample:true},
  {name:'explicit false',raw:'{"_v":3,"fps":false,"fpsCorner":"right","future":{"x":4}}',visible:false,corner:'right'},
  {name:'recognized override',raw:'{"_v":3,"fps":true,"fpsCorner":"right","unknown":7}',visible:true,corner:'right'},
  {name:'legacy migration read only',raw:'{"_v":2,"fps":true,"fpsCorner":"right","unrelated":"keep"}',visible:true,corner:'left'},
  {name:'missing FPS value, unknown corner',raw:'{"_v":3,"fpsCorner":"future","unrelated":null}',visible:true,corner:'left'},
  {name:'malformed values',raw:'{"_v":"3","fps":"false","fpsCorner":"right"}',visible:true,corner:'left'},
];
let browser;
try {
  browser=await chromium.launch({timeout:10000,args:['--use-angle=swiftshader','--enable-unsafe-swiftshader',
    '--disable-background-networking','--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1']});
  for (const fixture of cases) {
    const context=await browser.newContext({serviceWorkers:'block'});
    let dials=0;
    try {
      await context.route('**/*',route=>{
        const u=new URL(route.request().url());
        return u.origin===origin&&assets.has(u.pathname)?route.continue():route.abort();
      });
      await context.routeWebSocket('**/*',ws=>{++dials;return ws.close();});
      await context.addInitScript(({raw,exact})=>{
        if(location.origin!==exact||window!==top)return;
        if(raw!==null)localStorage.setItem('rise.mods',raw);
        globalThis.radioTestWrites=0;
        for(const action of ['setItem','removeItem','clear']) {
          const old=Storage.prototype[action];
          Storage.prototype[action]=function(...args){
            if(action==='clear'||args[0]==='rise.mods')++globalThis.radioTestWrites;
            return old.apply(this,args);
          };
        }
      },{raw:fixture.raw,exact:origin});
      const page=await context.newPage();
      await page.goto(origin+'/?renderer=webgl2');
      const status=page.locator('#status'),hud=page.locator('#radio-fps-hud'),canvas=page.locator('#game');
      await page.waitForFunction(()=>['ready','error'].includes(document.querySelector('#status')?.dataset.state));
      assert.equal(await status.getAttribute('data-state'),'ready',fixture.name+': renderer');
      assert.equal(await status.getAttribute('data-renderer'),'webgl2');
      assert.equal(await hud.getAttribute('data-corner'),fixture.corner,fixture.name);
      if(fixture.visible) {
        await page.waitForFunction(()=>!document.querySelector('#radio-fps-hud')?.hidden,null,{timeout:4000});
        assert.match(await hud.textContent(),/^\d+ FPS$/);
      } else {
        await page.waitForTimeout(650);
        assert.equal(await hud.isHidden(), true,fixture.name);
        assert.equal(await hud.textContent(),'',fixture.name);
      }
      if(fixture.sample){
        await page.waitForFunction(()=>document.querySelector('#radio-fps-hud').textContent==='0 FPS',
          null,{timeout:4000});
        const before=Number(await canvas.getAttribute('data-frame'));
        await canvas.focus();
        await page.keyboard.down('d');
        try {
          await page.waitForFunction(old=>{
            const after=Number(document.querySelector('#game')?.dataset.frame);
            const rate=Number.parseInt(document.querySelector('#radio-fps-hud')?.textContent,10);
            return after>old+4&&rate>=5;
          },before,{timeout:4500});
        }finally{await page.keyboard.up('d');}
      }
      assert.deepEqual(await page.evaluate(()=>({
        raw:localStorage.getItem('rise.mods'),writes:globalThis.radioTestWrites,
      })),{raw:fixture.raw,writes:0},fixture.name);
      assert.equal(dials,0);
    } finally { await context.close(); }
  }
  console.log('Chromium WebGL2: synthetic original FPS settings are read-only; idle and actual terrain draws differ.');
} finally {
  await browser?.close();
  await new Promise(resolve=>http.close(resolve));
}
