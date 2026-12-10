import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {createServer} from 'node:http';
import {test} from 'node:test';
import {chromium} from 'playwright';

const surfaces = [
  {page:'/local-secure-craft-recipes.html',script:'/local-secure-craft-storage.js',style:'/local-secure-craft.css',
    exported:'probe_eagler_local_secure_craft_storage',
    error:'Secure crafting storage requires its exact HTTPS loopback page'},
  {page:'/local-secure-craft-storage.html',script:'/local-secure-craft-storage.js',style:'/local-secure-craft.css',
    exported:'probe_eagler_local_secure_craft_storage',
    error:'Secure crafting storage requires its exact HTTPS loopback page'},
  {page:'/local-secure-craft.html',script:'/local-secure-craft.js',style:'/local-secure-craft.css',
    exported:'probe_eagler_local_secure_craft',
    error:'Secure crafting requires its exact HTTPS loopback page'},
  {page:'/local-secure-profile.html',script:'/local-secure-profile.js',
    exported:'probe_eagler_local_secure_profile',
    error:'Secure local profile requires its exact HTTPS loopback page'},
  {page:'/local-secure-survival.html',script:'/local-survival-sandbox.js',
    exported:'probe_eagler_local_secure_survival',
    error:'Secure local Survival requires its exact HTTPS loopback page'},
  {page:'/local-secure-sandbox.html',script:'/local-sandbox.js',
    exported:'probe_eagler_local_secure_sandbox',
    error:'Secure local Creative sandbox requires its exact HTTPS loopback page'},
];
for(const surface of surfaces){
test(`packaged ${surface.page} and its Rust binder both reject HTTP loopback`, {timeout:18000}, async () => {
  const assets = new Map([
    [surface.page, 'text/html; charset=utf-8'],
    [surface.script, 'text/javascript; charset=utf-8'],
    [surface.style ?? '/local-creative-roundtrip.css', 'text/css; charset=utf-8'],
    ['/pkg/radio_rust_web.js', 'text/javascript; charset=utf-8'],
    ['/pkg/radio_rust_web_bg.wasm', 'application/wasm'],
  ]);
  const seen = new Set();
  let upgrades = 0;
  const server = createServer(async (req, res) => {
    const path = new URL(req.url, 'http://127.0.0.1/').pathname;
    if (req.method !== 'GET' || !assets.has(path)) { res.writeHead(404).end(); return; }
    try {
      const body = await readFile(new URL('../site' + path, import.meta.url));
      seen.add(path);
      res.writeHead(200, {'content-type':assets.get(path)}).end(body);
    } catch {
      res.writeHead(500).end();
    }
  });
  server.on('upgrade', (_req, socket) => { ++upgrades; socket.destroy(); });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  const origin = 'http://127.0.0.1:' + server.address().port;
  let browser;
  try {
    browser = await chromium.launch({timeout:8000, args:[
      '--disable-background-networking', '--disable-component-update',
      '--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1',
    ]});
    const page = await browser.newPage({serviceWorkers:'block'});
    await page.route('**/*', route => {
      const href = new URL(route.request().url());
      if (href.origin === origin && assets.has(href.pathname)) return route.continue();
      return route.abort();
    });
    await page.addInitScript(() => {
      globalThis.secureFixtureDialAttempts = 0;
      globalThis.WebSocket = new Proxy(WebSocket, {
        construct() {
          ++globalThis.secureFixtureDialAttempts;
          throw new Error('HTTP fixture unexpectedly attempted a game socket');
        },
      });
    });
    await page.goto(origin + surface.page);
    assert.equal(await page.locator('#local-session-status').getAttribute('data-state'), 'blocked');
    const join = page.locator('#local-join');
    assert.equal(await join.isDisabled(), true);
    assert.equal(seen.has('/pkg/radio_rust_web_bg.wasm'), false);
    assert.equal(seen.has('/pkg/radio_rust_web.js'), false);
    // Chromium treats HTTP loopback as potentially trustworthy. The raw
    // Rust entry still requires HTTPS even for a real enabled trusted click.
    await page.evaluate(async exported => {
      const pkg = await import('/pkg/radio_rust_web.js');
      await pkg.default();
      const join = document.getElementById('local-join');
      join.disabled = false;
      join.addEventListener('click', event => {
        globalThis.secureFixtureEvent = event.isTrusted;
        try { pkg[exported](event); }
        catch (error) { globalThis.secureFixtureRejection = String(error); }
      }, {once:true});
    },surface.exported);
    await join.click();
    const proof = await page.evaluate(() => ({
      potentiallyTrustworthy: globalThis.isSecureContext,
      trusted: globalThis.secureFixtureEvent,
      rejection: globalThis.secureFixtureRejection,
      attempts: globalThis.secureFixtureDialAttempts,
    }));
    assert.deepEqual(proof, {
      potentiallyTrustworthy:true,
      trusted:true,
      rejection:surface.error,
      attempts:0,
    });
    assert.equal(upgrades, 0);
    assert.deepEqual(seen, new Set(assets.keys()));
  } finally {
    await browser?.close();
    await new Promise(resolve => server.close(resolve));
  }
});
}
