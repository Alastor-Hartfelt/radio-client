import assert from 'node:assert/strict';
import { mkdtemp, mkdir, rm, writeFile } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { pathToFileURL } from 'node:url';
import { formatPreviewSizes, previewSizes } from '../scripts/preview-size.mjs';
import { formatLocalPlaySizes, localPlaySizes, formatLocalCraftSizes, localCraftSizes, formatLocalDoorSizes, localDoorSizes } from '../scripts/report-preview-size.mjs';

async function makePackage(t) {
  const directory = await mkdtemp(path.join(os.tmpdir(), 'radio-preview-size-'));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const site = pathToFileURL(directory + path.sep);
  await mkdir(new URL('pkg/', site));
  for (const [name, size] of [
    ['index.html', 100],
    ['pkg/radio_rust_web.js', 200],
    ['pkg/radio_rust_web_bg.wasm', 500],
    ['webgpu.js', 300],
    ['pkg/radio_rust_web.d.ts', 4000],
  ]) {
    await writeFile(new URL(name, site), Buffer.alloc(size, 65));
  }
  return site;
}

test('startup estimates exclude declarations and distinguish optional WebGPU bytes', async t => {
  const result = await previewSizes(await makePackage(t));
  assert.deepEqual(result.assets.map(a => a.raw), [100, 200, 500, 300]);
  assert.equal(result.forcedWebGl2.raw, 800);
  assert.equal(result.withWebGpuProbe.raw, 1100);
  assert.equal(result.withWebGpuProbe.gzip - result.forcedWebGl2.gzip, result.assets[3].gzip);
  assert.ok(result.forcedWebGl2.gzip < result.forcedWebGl2.raw);
  assert.match(formatPreviewSizes(result), /not whole-game size/);
});

test('missing or empty required package assets cannot silently reduce the estimate', async t => {
  const site = await makePackage(t);
  const wasm = new URL('pkg/radio_rust_web_bg.wasm', site);
  await rm(wasm);
  await assert.rejects(previewSizes(site), { code: 'ENOENT' });
  await writeFile(wasm, '');
  await assert.rejects(previewSizes(site), /Empty preview asset/);
  await assert.rejects(previewSizes(new URL('https://example.invalid/site/')), /local package/);
});

const localHTML = '<script src="./local-play.js" type="module"></script>';
const localJS = "const wasm = await import('./pkg/radio_rust_web.js');";

async function makeLocalPlay(site) {
  await writeFile(new URL('local-play.html', site), localHTML);
  await writeFile(new URL('local-play.js', site), localJS);
}

test('complete standalone local play is gzip-accounted separately from both preview startup paths', async t => {
  const site = await makePackage(t);
  const before = await previewSizes(site);
  await makeLocalPlay(site);
  assert.deepEqual(await previewSizes(site), before);
  const addOn = await localPlaySizes(site);
  assert.deepEqual(addOn.assets.map(a => [a.name, a.raw]), [
    ['local-play.html', Buffer.byteLength(localHTML)],
    ['local-play.js', Buffer.byteLength(localJS)],
  ]);
  assert.equal(addOn.total.raw, Buffer.byteLength(localHTML) + Buffer.byteLength(localJS));
  assert.equal(addOn.total.gzip, addOn.assets[0].gzip + addOn.assets[1].gzip);
  assert.match(formatLocalPlaySizes(addOn), /not preview startup/);
  assert.match(formatLocalPlaySizes(addOn), /not measured network transfer/);
});

test('fails closed on missing, invalid or unlinked standalone package assets', async t => {
  const site = await makePackage(t);
  await assert.rejects(localPlaySizes(site), { code: 'ENOENT' });
  await makeLocalPlay(site);
  const html = new URL('local-play.html', site);
  const js = new URL('local-play.js', site);
  await writeFile(js, '');
  await assert.rejects(localPlaySizes(site), /source size or type/);
  await writeFile(js, Buffer.alloc(512 * 1024 + 1));
  await assert.rejects(localPlaySizes(site), /source size or type/);
  await writeFile(js, '// missing glue');
  await assert.rejects(localPlaySizes(site), /packaged shared Wasm glue/);
  await writeFile(js, localJS);
  await writeFile(html, '<script type="module" data-src="./local-play.js"></script>');
  await assert.rejects(localPlaySizes(site), /must load its own local-play.js module/);
  await writeFile(html, '<script src="./local-play.js"></script>');
  await assert.rejects(localPlaySizes(site), /must load its own local-play.js module/);
  await assert.rejects(localPlaySizes(new URL('https://example.invalid/')), /local package/);
});

test('ordinary index, glue and conditional WebGPU sources cannot reference local play', async t => {
  const site = await makePackage(t);
  await makeLocalPlay(site);
  for (const [file, original] of [
    ['index.html', '<link rel="prefetch" href="./local-play.html">'],
    ['pkg/radio_rust_web.js', 'import "../local-play.js";'],
    ['webgpu.js', 'await import("./local-play.js");'],
  ]) {
    await writeFile(new URL(file, site), original);
    await assert.rejects(localPlaySizes(site), /must not be referenced by startup source/);
    await writeFile(new URL(file, site), 'ordinary source');
  }
  assert.equal((await localPlaySizes(site)).assets.length, 2);
});

test('local join accounts for the shared renderer on a separate conditional path', async t => {
  const site = await makePackage(t);
  const regular = await previewSizes(site);
  await makeLocalPlay(site);
  assert.equal((await localPlaySizes(site)).withRenderer, null);
  const rendererImport = "\nawait import('./webgpu.js');";
  await writeFile(new URL('local-play.js', site), localJS + rendererImport);
  const local = await localPlaySizes(site);
  assert.deepEqual(await previewSizes(site), regular);
  assert.equal(local.total.raw, Buffer.byteLength(localHTML + localJS + rendererImport));
  assert.deepEqual(local.renderer, regular.assets[3]);
  assert.deepEqual(local.withRenderer, {
    raw: local.total.raw + local.renderer.raw,
    gzip: local.total.gzip + local.renderer.gzip,
  });
  assert.match(formatLocalPlaySizes(local), /shared, conditional/);
  assert.match(formatLocalPlaySizes(local), /if not cached/);
});

test('optional crafting files have their own size and cannot load from normal startup', async t => {
  const site = await makePackage(t);
  await makeLocalPlay(site);
  const html = new URL('local-craft.html', site);
  const main = new URL('local-craft.js', site);
  await writeFile(html, localHTML);
  await writeFile(main, localJS);
  await assert.rejects(localCraftSizes(site), /must load its own local-craft.js module/);
  await writeFile(html, localHTML.replace('local-play.js', 'local-craft.js'));
  const result = await localCraftSizes(site);
  assert.deepEqual(result.assets.map(a => a.name), ['local-craft.html', 'local-craft.js']);
  assert.match(formatLocalCraftSizes(result), /local crafting assets/);
  assert.equal(result.renderer, null);
  await writeFile(new URL('index.html', site), '<link rel="prefetch" href="./local-craft.html">');
  await assert.rejects(localPlaySizes(site), /must not be referenced by startup source/);
  await assert.rejects(localCraftSizes(site), /must not be referenced by startup source/);
});

test('optional door controls are accounted separately and not reachable from preview startup', async t => {
  const site = await makePackage(t);
  const before = await previewSizes(site);
  await writeFile(new URL('local-door.html', site), '<script type="module" src="./local-door.js"></script>');
  await writeFile(new URL('local-door.js', site), localJS);
  assert.deepEqual(await previewSizes(site), before);
  const door = await localDoorSizes(site);
  assert.deepEqual(door.assets.map(a => a.name), ['local-door.html', 'local-door.js']);
  assert.match(formatLocalDoorSizes(door), /local door assets \(not preview startup\)/);
  await writeFile(new URL('webgpu.js', site), 'import("./local-door.js")');
  await assert.rejects(localDoorSizes(site), /must not be referenced by startup source/);
});
