import assert from 'node:assert/strict';
import {execFile} from 'node:child_process';
import {mkdtemp, realpath, rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {promisify} from 'node:util';

const root = await realpath(fileURLToPath(new URL('../', import.meta.url)));
const working = await realpath(await mkdtemp(join(tmpdir(), 'radio-static-artifact-')));
const destination = join(working, 'public');
const manifest = join(working, 'manifest');
const run = promisify(execFile);
try {
  await run('bash', [join(root, 'scripts/package-static-preview.sh'), join(root, 'site'), destination, manifest],
    {cwd:root, timeout:10000});
  for (const mode of ['webgl2','unavailable','context-failed']) {
    const {stdout} = await run(process.execPath, ['tests/browser-smoke.mjs', mode, '--static-artifact', destination],
      {cwd:root, timeout:30000});
    assert.match(stdout, /Rust terrain rendered and W moved the camera/);
    process.stdout.write(stdout);
  }
  console.log('Exact four-file static Radio artifact verified in Chromium (no operator routes, relay, or deployment).');
} finally {
  await rm(working,{recursive:true,force:true});
}
