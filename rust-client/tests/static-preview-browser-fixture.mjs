import assert from 'node:assert/strict';
import {execFile} from 'node:child_process';
import {mkdtemp, realpath, rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {verifyStaticPreview} from '../scripts/verify-static-preview.mjs';
import {fileURLToPath} from 'node:url';
import {promisify} from 'node:util';

const root = await realpath(fileURLToPath(new URL('../', import.meta.url)));
const paths = process.argv.slice(2);
assert.ok(paths.length === 0 || paths.length === 2,
  'usage: static-preview-browser-fixture.mjs [OUTPUT_DIR MANIFEST_JSON]');
const working = paths.length === 0 ? await realpath(await mkdtemp(join(tmpdir(), 'radio-static-artifact-'))) : null;
const [destination, manifest] = working ? [join(working, 'public'), join(working, 'manifest')] : paths;
const run = promisify(execFile);
try {
  if (working) await run('bash',
    [join(root, 'scripts/package-static-preview.sh'), join(root, 'site'), destination, manifest],
    {cwd:root, timeout:10000});
  const before = await verifyStaticPreview(destination, manifest);
  for (const mode of ['webgl2','unavailable','context-failed']) {
    const {stdout} = await run(process.execPath, ['tests/browser-smoke.mjs', mode, '--static-artifact', destination],
      {cwd:root, timeout:30000});
    assert.match(stdout, /Rust terrain rendered and W moved the camera/);
    process.stdout.write(stdout);
  }
  assert.deepEqual(await verifyStaticPreview(destination, manifest), before, 'archive bytes changed during Chromium test');
  console.log('Exact four-file static Radio artifact verified in Chromium (no operator routes, relay, or deployment).');
} finally {
  if (working) await rm(working,{recursive:true,force:true});
}
