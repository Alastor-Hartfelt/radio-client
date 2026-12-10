import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {createServer} from 'node:http';
import {chromium} from 'playwright';

const assets = new Map([
  ['/', ['index.html','text/html']],
  ['/pkg/radio_rust_web.js', ['pkg/radio_rust_web.js','text/javascript']],
  ['/pkg/radio_rust_web_bg.wasm', ['pkg/radio_rust_web_bg.wasm','application/wasm']],
]);
const http = createServer(async (request,response)=>{
  const entry=assets.get(new URL(request.url,'http://127.0.0.1').pathname);
  if(request.method!=='GET'||!entry)return response.writeHead(404).end();
  try {
    const body=await readFile(new URL('../site/'+entry[0],import.meta.url));
    response.writeHead(200,{'content-type':entry[1],'x-content-type-options':'nosniff'}).end(body);
  } catch { response.writeHead(500).end(); }
});
await new Promise(resolve=>http.listen(0,'127.0.0.1',resolve));
const origin='http://127.0.0.1:'+http.address().port;
const original='{"_v":3,"fps":true,"fpsCorner":"left","future":{"unrelated":1}}';
let browser, sockets=0;
try{
  browser=await chromium.launch({timeout:10000,args:['--use-angle=swiftshader','--enable-unsafe-swiftshader',
    '--disable-background-networking','--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1']});
  const context=await browser.newContext({serviceWorkers:'block'});
  await context.route('**/*',route=>{
    const u=new URL(route.request().url());
    return u.origin===origin&&assets.has(u.pathname)?route.continue():route.abort();
  });
  await context.routeWebSocket('**/*',ws=>{++sockets;return ws.close();});
  await context.addInitScript(({exact,raw})=>{
    if(location.origin!==exact||window!==top)return;
    const originalSet=Storage.prototype.setItem;
    if(localStorage.getItem('rise.mods')===null)originalSet.call(localStorage,'rise.mods',raw);
    globalThis.radioDraftTestWrites=0;
    for(const method of ['setItem','removeItem','clear']){
      const old=Storage.prototype[method];
      Storage.prototype[method]=function(...args){
        ++globalThis.radioDraftTestWrites;
        return old.apply(this,args);
      };
    }
  },{exact:origin,raw:original});
  const page=await context.newPage();
  const status=page.locator('#status'), hud=page.locator('#radio-fps-hud'), game=page.locator('#game');
  const trigger=page.locator('#radio-mods-trigger'), dialog=page.locator('#radio-mods'),
    enabled=page.locator('#radio-fps-enabled'), corner=page.locator('#radio-fps-corner'),
    apply=page.locator('#radio-mods-apply'), cancel=page.locator('#radio-mods-cancel');
  const url=origin+'/?renderer=webgl2';
  const ready=async()=>{
    await page.waitForFunction(()=>document.getElementById('radio-mods-trigger')?.disabled===false);
    assert.equal(await status.getAttribute('data-renderer'),'webgl2');
    await hud.waitFor({state:'visible'});
  };
  assert.ok((await page.goto(url))?.ok());
  await ready();
  assert.equal(await hud.getAttribute('data-corner'),'left');
  await trigger.dispatchEvent('click');
  assert.equal(await dialog.isHidden(),true);
  await game.focus();
  await page.keyboard.press('ShiftLeft');
  assert.equal(await dialog.isHidden(),true);
  await page.keyboard.press('ShiftRight');
  await dialog.waitFor({state:'visible'});
  assert.equal(await enabled.isChecked(),true);
  assert.equal(await corner.inputValue(),'left');
  await corner.selectOption('right');
  assert.equal(await hud.getAttribute('data-corner'),'left','staged change must not apply');
  await page.keyboard.press('Escape');
  await dialog.waitFor({state:'hidden'});
  assert.ok(await game.evaluate(node=>document.activeElement===node));
  await hud.waitFor({state:'visible'});
  assert.equal(await hud.getAttribute('data-corner'),'left');
  await trigger.click();
  await dialog.waitFor({state:'visible'});
  await enabled.uncheck();
  await corner.selectOption('right');
  await apply.click();
  await dialog.waitFor({state:'hidden'});
  await page.waitForFunction(()=>document.getElementById('radio-fps-hud')?.dataset.corner==='right');
  assert.equal(await hud.isHidden(),true);
  await trigger.click();
  await dialog.waitFor({state:'visible'});
  assert.equal(await enabled.isChecked(),false);
  assert.equal(await corner.inputValue(),'right');
  await enabled.check();
  await cancel.click();
  await dialog.waitFor({state:'hidden'});
  assert.equal(await hud.isHidden(),true,'Cancel may not enable the meter');
  await trigger.click();
  await dialog.waitFor({state:'visible'});
  await enabled.check();
  await apply.click();
  await dialog.waitFor({state:'hidden'});
  await hud.waitFor({state:'visible'});
  assert.equal(await hud.getAttribute('data-corner'),'right');
  assert.deepEqual(await page.evaluate(()=>({raw:localStorage.getItem('rise.mods'),writes:globalThis.radioDraftTestWrites})),
    {raw:original,writes:0});
  assert.ok((await page.reload())?.ok());
  await ready();
  assert.equal(await hud.getAttribute('data-corner'),'left','reload must use the unchanged legacy settings');
  assert.deepEqual(await page.evaluate(()=>({raw:localStorage.getItem('rise.mods'),writes:globalThis.radioDraftTestWrites})),
    {raw:original,writes:0});
  assert.equal(sockets,0);
  console.log('Chromium WebGL2: Right Shift opens Mods; Apply affects only this session, Cancel/Escape discard; no storage writes.');
} finally {
  await browser?.close();
  await new Promise(resolve=>http.close(resolve));
}
