import { appendFile, lstat, readFile } from 'node:fs/promises';
import { pathToFileURL } from 'node:url';
import { gzipSync } from 'node:zlib';
import { conditionalAssets, formatPreviewSizes, previewSizes, startupAssets } from './preview-size.mjs';

const previewSources = [...startupAssets, ...conditionalAssets].filter(name => /\.(?:html|js)$/.test(name));
const MAX_SOURCE_BYTES = 512 * 1024;
const addonReference = /\blocal-(?:play|craft|door)\.(?:js|html)\b/i;

async function source(base, name) {
  const url = new URL(name, base);
  const stats = await lstat(url);
  if (!stats.isFile() || stats.size < 1 || stats.size > MAX_SOURCE_BYTES)
    throw new Error(`Invalid packaged source size or type: ${name}`);
  const bytes = await readFile(url);
  if (!bytes.length || bytes.length > MAX_SOURCE_BYTES)
    throw new Error(`Invalid packaged source size: ${name}`);
  return bytes;
}

// Fixed names and literal references only, not a general JS/HTML parser.
// The packaged browser suite verifies actual default-page network behavior.
export const localPlaySizes = site => localAddonSizes(site, 'local-play');
export const localCraftSizes = site => localAddonSizes(site, 'local-craft');
export const localDoorSizes = site => localAddonSizes(site, 'local-door');

async function localAddonSizes(site, stem) {
  const base = new URL('./', site);
  if (base.protocol !== 'file:') throw new TypeError('Local add-on size requires a local package');
  for (const name of previewSources) {
    if (addonReference.test((await source(base, name)).toString('utf8')))
      throw new Error(`Standalone test pages must not be referenced by startup source: ${name}`);
  }
  const localAssets = [stem + '.html', stem + '.js'];
  const files = await Promise.all(localAssets.map(name => source(base, name)));
  const [html, module] = files.map(bytes => bytes.toString('utf8'));
  if (![...html.matchAll(/<script\b([^>]*)>/gi)].some(([, attributes]) =>
    /(?:^|\s)type\s*=\s*["']module["']/i.test(attributes)
      && (/(?:^|\s)src\s*=\s*["'](?:\.\/|\/)?(local-(?:play|craft|door)\.js)["']/i.exec(attributes)?.[1]
        === localAssets[1])))
    throw new Error(`Standalone ${localAssets[0]} must load its own ${localAssets[1]} module`);
  if (!/\bimport\s*\(\s*["'](?:\.\/|\/)?pkg\/radio_rust_web\.js["']\s*\)/.test(module))
    throw new Error(`Standalone ${localAssets[1]} must reference the packaged shared Wasm glue`);
  const assets = files.map((bytes, i) => ({
    name: localAssets[i], raw: bytes.length, gzip: gzipSync(bytes, { level: 9 }).length,
  }));
  const total = assets.reduce((sum, asset) => ({
    raw: sum.raw + asset.raw, gzip: sum.gzip + asset.gzip,
  }), { raw: 0, gzip: 0 });
  const optionalRenderer = /\bimport\s*\(\s*["'](?:\.\/|\/)?webgpu\.js["']\s*\)/.test(module)
    ? await source(base, 'webgpu.js')
    : null;
  const renderer = optionalRenderer && {
    name: 'webgpu.js',
    raw: optionalRenderer.length,
    gzip: gzipSync(optionalRenderer, { level: 9 }).length,
  };
  const withRenderer = renderer && {
    raw: total.raw + renderer.raw,
    gzip: total.gzip + renderer.gzip,
  };
  return { assets, total, renderer, withRenderer };
}

export const formatLocalPlaySizes = sizes => formatLocalAddonSizes('local play', sizes);
export const formatLocalCraftSizes = sizes => formatLocalAddonSizes('local crafting', sizes);
export const formatLocalDoorSizes = sizes => formatLocalAddonSizes('local door', sizes);

function formatLocalAddonSizes(title, { assets, total, renderer, withRenderer }) {
  const row = (name, { raw, gzip }) => `| ${name} | ${raw} | ${gzip} |`;
  return [
    `### Standalone opt-in ${title} assets (not preview startup)`,
    '',
    '| Asset | Raw bytes | Estimated gzip-9 bytes |',
    '| --- | ---: | ---: |',
    ...assets.map(asset => row('`' + asset.name + '`', asset)),
    row('Standalone assets only', total),
    ...(renderer ? [row('`webgpu.js` (shared, conditional)', renderer),
      row('With WebGPU module, if not cached', withRenderer)] : []),
    '',
    'Shared Wasm and glue are reported above, not duplicated in this add-on total. This is not measured network transfer.',
  ].join('\n');
}

if (process.argv[1] && pathToFileURL(process.argv[1]).href === import.meta.url) {
  const site = new URL('../site/', import.meta.url);
  const report = [
    formatPreviewSizes(await previewSizes(site)),
    formatLocalPlaySizes(await localPlaySizes(site)),
    formatLocalCraftSizes(await localCraftSizes(site)),
    formatLocalDoorSizes(await localDoorSizes(site)),
  ].join('\n\n');
  console.log(report);
  const summary = process.env.GITHUB_STEP_SUMMARY;
  if (summary) await appendFile(summary, report + '\n\n');
}
