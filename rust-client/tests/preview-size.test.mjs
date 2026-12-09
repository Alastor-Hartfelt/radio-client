import assert from 'node:assert/strict';
import { mkdtemp, mkdir, rm, writeFile } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { pathToFileURL } from 'node:url';
import { formatPreviewSizes, previewSizes } from '../scripts/preview-size.mjs';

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
