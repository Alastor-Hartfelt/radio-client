import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {createServer} from 'node:http';
import {test} from 'node:test';
import {chromium} from 'playwright';

const assets = new Map([
  ['/local-secure-profile.html', 'text/html; charset=utf-8'],
  ['/local-secure-profile.js', 'text/javascript; charset=utf-8'],
  ['/local-creative-roundtrip.css', 'text/css; charset=utf-8'],
  ['/pkg/radio_rust_web.js', 'text/javascript; charset=utf-8'],
  ['/pkg/radio_rust_web_bg.wasm', 'application/wasm'],
]);

test('packaged secure profile and direct Wasm binder both reject HTTP loopback', {timeout:18000}, async () => {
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
    await page.goto(origin + '/local-secure-profile.html');
    assert.equal(await page.locator('#local-session-status').getAttribute('data-state'), 'blocked');
    const join = page.locator('#local-join');
    assert.equal(await join.isDisabled(), true);
    assert.equal(seen.has('/pkg/radio_rust_web_bg.wasm'), false);
    assert.equal(seen.has('/pkg/radio_rust_web.js'), false);
    // Chromium treats HTTP loopback as potentially trustworthy. The raw
    // Rust entry still requires HTTPS even for a real enabled trusted click.
    await page.evaluate(async () => {
      const pkg = await import('/pkg/radio_rust_web.js');
      await pkg.default();
      const join = document.getElementById('local-join');
      join.disabled = false;
      join.addEventListener('click', event => {
        globalThis.secureFixtureEvent = event.isTrusted;
        try { pkg.probe_eagler_local_secure_profile(event); }
        catch (error) { globalThis.secureFixtureRejection = String(error); }
      }, {once:true});
    });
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
      rejection:'Secure local profile requires its exact HTTPS loopback page',
      attempts:0,
    });
    assert.equal(upgrades, 0);
    assert.deepEqual(seen, new Set(assets.keys()));
  } finally {
    await browser?.close();
    await new Promise(resolve => server.close(resolve));
  }
});
