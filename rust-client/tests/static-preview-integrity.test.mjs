import assert from 'node:assert/strict';
import {execFile} from 'node:child_process';
import {mkdir, mkdtemp, readFile, realpath, rm, symlink, writeFile} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {test} from 'node:test';
import {fileURLToPath} from 'node:url';
import {promisify} from 'node:util';
import {verifyStaticPreview} from '../scripts/verify-static-preview.mjs';

const packager = fileURLToPath(new URL('../scripts/package-static-preview.sh',import.meta.url));
const run = promisify(execFile);
const paths=['index.html','webgpu.js','pkg/radio_rust_web.js','pkg/radio_rust_web_bg.wasm'];

async function packaged(t) {
  const root=await realpath(await mkdtemp(join(tmpdir(),'radio-static-integrity-')));
  t.after(()=>rm(root,{recursive:true,force:true}));
  const source=join(root,'site');
  const output=join(root,'public');
  const manifest=join(root,'integrity.json');
  await mkdir(join(source,'pkg'),{recursive:true});
  for (const [i,path] of paths.entries()) await writeFile(join(source,path),i===3
    ? Buffer.from([0,97,115,109,1,0,0,0]) : ['<!doctype html>','export {};\n','export default {};\n'][i]);
  await run('bash',[packager,source,output,manifest],{timeout:5000});
  return {root,source,output,manifest};
}

test('rechecks the four actual copied asset hashes and sizes without repackaging', async t=>{
  const {output,manifest}=await packaged(t);
  const original=await readFile(manifest,'utf8');
  const files=await verifyStaticPreview(output,manifest);
  assert.deepEqual(Object.keys(files),paths);
  assert.equal(files[paths[3]].bytes,8);
  assert.equal(await readFile(manifest,'utf8'),original);
  assert.deepEqual(await verifyStaticPreview(output,manifest),files);
});

test('asset mutation at the same length and extra runtime files fail closed', async t=>{
  const first=await packaged(t);
  await writeFile(join(first.output,'webgpu.js'),'export {x};');
  await assert.rejects(verifyStaticPreview(first.output,first.manifest), /does not match/);
  const second=await packaged(t);
  await writeFile(join(second.output,'local-preview.html'),'<title>Out of scope</title>');
  await assert.rejects(verifyStaticPreview(second.output,second.manifest));
});

test('refuses a duplicate, rewritten, or mislocated manifest', async t=>{
  const {output,manifest}=await packaged(t);
  const bytes=await readFile(manifest,'utf8');
  await writeFile(manifest,bytes.replace('"schema": 1','"schema": 2, "schema": 1'));
  await assert.rejects(verifyStaticPreview(output,manifest),/does not match/);
  const privateFile=join(output,'manifest.json');
  await writeFile(privateFile,bytes);
  await assert.rejects(verifyStaticPreview(output,privateFile),/outside static root/);
});

test('refuses symlink asset, package directory, or manifest leaves', async t=>{
  const {root,source,output,manifest}=await packaged(t);
  const alias=join(root,'alias.json');
  await symlink(manifest,alias);
  await assert.rejects(verifyStaticPreview(output,alias),/nonsymlink/);
  await rm(join(output,'index.html'));
  await symlink(join(source,'index.html'),join(output,'index.html'));
  await assert.rejects(verifyStaticPreview(output,manifest));
  await rm(join(output,'pkg'),{recursive:true});
  await symlink(join(source,'pkg'),join(output,'pkg'));
  await assert.rejects(verifyStaticPreview(output,manifest),/regular pkg directory/);
});
