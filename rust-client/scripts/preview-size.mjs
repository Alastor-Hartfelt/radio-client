import { readFile } from 'node:fs/promises';
import { gzipSync } from 'node:zlib';

export const startupAssets = Object.freeze([
  'index.html',
  'pkg/radio_rust_web.js',
  'pkg/radio_rust_web_bg.wasm',
]);
export const conditionalAssets = Object.freeze(['webgpu.js']);

export async function previewSizes(site) {
  const base = new URL('./', site);
  if (base.protocol !== 'file:') throw new TypeError('Preview size requires a local package');
  const assets = await Promise.all([...startupAssets, ...conditionalAssets].map(async name => {
    const bytes = await readFile(new URL(name, base));
    if (!bytes.length) throw new Error('Empty preview asset: ' + name);
    return { name, raw: bytes.length, gzip: gzipSync(bytes, { level: 9 }).length };
  }));
  const total = count => assets.slice(0, count).reduce((sum, asset) => ({
    raw: sum.raw + asset.raw, gzip: sum.gzip + asset.gzip,
  }), { raw: 0, gzip: 0 });
  return { assets, forcedWebGl2: total(startupAssets.length), withWebGpuProbe: total(assets.length) };
}

export function formatPreviewSizes({ assets, forcedWebGl2, withWebGpuProbe }) {
  const row = (name, { raw, gzip }) => '| ' + name + ' | ' + raw + ' | ' + gzip + ' |';
  return [
    '### Isolated Rust preview startup asset bytes',
    '',
    '| Asset | Raw bytes | Estimated gzip-9 bytes |',
    '| --- | ---: | ---: |',
    ...assets.map(a => row('`' + a.name + '`', a)),
    row('Forced WebGL2 total', forcedWebGl2),
    row('With WebGPU attempt total', withWebGpuProbe),
    '',
    'Compression estimate excludes HTTP overhead, cache behavior, and game assets. This is not whole-game size or measured network transfer.',
  ].join('\n');
}
