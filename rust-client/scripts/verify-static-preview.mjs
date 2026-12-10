import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {constants} from 'node:fs';
import {lstat, open, readdir, realpath} from 'node:fs/promises';
import {isAbsolute, join, normalize, relative} from 'node:path';
import {pathToFileURL} from 'node:url';

const limits = new Map([
  ['index.html', 512 * 1024],
  ['webgpu.js', 2 * 1024 * 1024],
  ['pkg/radio_rust_web.js', 4 * 1024 * 1024],
  ['pkg/radio_rust_web_bg.wasm', 32 * 1024 * 1024],
]);
const wasmHeader = Buffer.from([0,97,115,109,1,0,0,0]);

async function unchangedRegular(name, limit, read) {
  const file = await open(name, constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK);
  try {
    const before = await file.stat({bigint:true});
    assert.ok(before.isFile() && before.size > 0n && before.size <= BigInt(limit), 'invalid asset size or kind');
    const result = await read(file, Number(before.size));
    const after = await file.stat({bigint:true});
    const leaf = await lstat(name,{bigint:true});
    assert.ok(leaf.isFile() && [after,leaf].every(s =>
      s.ino === before.ino && s.dev === before.dev && s.size === before.size &&
      s.ctimeNs === before.ctimeNs && s.mtimeNs === before.mtimeNs), 'file changed during verification');
    return result;
  } finally {
    await file.close();
  }
}

async function metadata(name, limit, wasm) {
  return unchangedRegular(name, limit, async (file, expected) => {
    const hash = createHash('sha256');
    let size = 0;
    let header = Buffer.alloc(0);
    for await (const chunk of file.createReadStream({end:expected - 1,autoClose:false})) {
      size += chunk.length;
      assert.ok(size <= expected);
      if (wasm && header.length < wasmHeader.length)
        header = Buffer.concat([header,chunk.subarray(0,wasmHeader.length - header.length)]);
      hash.update(chunk);
    }
    assert.equal(size, expected);
    if (wasm) assert.ok(header.equals(wasmHeader), 'expected a version-1 Wasm binary');
    return {bytes:size,sha256:hash.digest('hex')};
  });
}

export async function verifyStaticPreview(root, manifest) {
  for (const p of [root,manifest]) {
    assert.ok(typeof p === 'string' && isAbsolute(p) && p === normalize(p) && !/[\x00-\x1f\x7f]/.test(p));
    assert.equal(await realpath(p),p,'static preview accepts only canonical nonsymlink paths');
  }
  const fromRoot = relative(root,manifest);
  assert.ok(fromRoot.startsWith('../'),'manifest must be outside static root');
  assert.ok((await lstat(root)).isDirectory(),'expected static directory');
  const pkg = join(root,'pkg');
  assert.ok((await lstat(pkg)).isDirectory(),'expected regular pkg directory');
  assert.deepEqual((await readdir(root)).sort(),['index.html','pkg','webgpu.js']);
  assert.deepEqual((await readdir(pkg)).sort(),['radio_rust_web.js','radio_rust_web_bg.wasm']);

  // Compare the packager's canonical form against freshly re-read asset bytes.
  // This also rejects duplicate keys, extra paths, and uncertain schema versions.
  const files = {};
  for (const [path,limit] of limits) files[path] = await metadata(join(root,path),limit,path.endsWith('.wasm'));
  const expected = JSON.stringify({schema:1,files},null,2)+'\n';
  const observed = await unchangedRegular(manifest,4096,async (file,size) => {
    const buffer = Buffer.alloc(size);
    const {bytesRead} = await file.read(buffer,0,size,0);
    assert.equal(bytesRead,size);
    return buffer.toString('utf8');
  });
  assert.equal(observed,expected,'integrity manifest does not match the exact static archive');
  return files;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  assert.equal(process.argv.length,4,'usage: verify-static-preview.mjs OUTPUT_DIR MANIFEST_JSON');
  const files = await verifyStaticPreview(...process.argv.slice(2));
  console.log('Verified four static preview assets and '+
    Object.values(files).reduce((total,file)=>total+file.bytes,0)+' exact archive bytes.');
}
