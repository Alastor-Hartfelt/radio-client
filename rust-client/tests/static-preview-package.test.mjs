import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {spawnSync} from 'node:child_process';
import {
  chmodSync, existsSync, lstatSync, mkdirSync, mkdtempSync, readFileSync,
  readdirSync, renameSync, rmSync, symlinkSync, writeFileSync,
} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import test from 'node:test';

const SCRIPT=fileURLToPath(new URL('../scripts/package-static-preview.sh',import.meta.url));
const CONTENT=new Map([
  ['index.html',Buffer.from('<!doctype html><title>Static Radio preview</title>\r\n')],
  ['webgpu.js',Buffer.from('export const preview = true;\n')],
  ['pkg/radio_rust_web.js',Buffer.from('export default async function init() {}\n')],
  ['pkg/radio_rust_web_bg.wasm',Buffer.from([0,97,115,109,1,0,0,0])],
]);
const PUBLIC=['index.html','pkg/radio_rust_web.js','pkg/radio_rust_web_bg.wasm','webgpu.js'];

function fixture(t){
  const root=mkdtempSync(join(tmpdir(),'radio-static-preview-'));
  t.after(()=>rmSync(root,{recursive:true,force:true}));
  const input=join(root,'locked site'),output=join(root,'new static'),manifest=join(root,'manifest.json');
  mkdirSync(join(input,'pkg'),{recursive:true});
  for(const [name,bytes] of CONTENT)writeFileSync(join(input,name),bytes,{mode:0o700});
  writeFileSync(join(input,'local-preview.html'),'local operator output must not ship');
  writeFileSync(join(input,'pkg/radio_rust_web.d.ts'),'export {};');
  mkdirSync(join(input,'server-helper'));
  writeFileSync(join(input,'server-helper/run.mjs'),'opaque, not published');
  symlinkSync('local-preview.html',join(input,'unselected-link'));
  return {root,input,output,manifest};
}

function invoke(input,output,manifest,options={}){
  const request=spawnSync('bash',[SCRIPT,input,output,manifest],
    {encoding:'utf8',timeout:5000,...options});
  assert.equal(request.error,undefined);
  assert.equal(request.signal,null);
  return request;
}
function assertSuccess(result){assert.equal(result.status,0,result.stderr);}
function assertFailure(result){
  assert.notEqual(result.status,0);
  assert.match(result.stderr,/^static preview package: /);
}
function existsEvenIfDangling(path){
  try{lstatSync(path);return true;}catch(error){if(error.code==='ENOENT')return false;throw error;}
}
function absent(...paths){for(const path of paths)assert.equal(existsEvenIfDangling(path),false,path);}
function tree(dir,prefix=''){
  return readdirSync(dir,{withFileTypes:true}).flatMap(entry=>{
    const relative=prefix+entry.name;
    if(entry.isDirectory())return tree(join(dir,entry.name),relative+'/');
    assert.equal(entry.isFile(),true);
    return relative;
  }).sort();
}
const mode=path=>lstatSync(path).mode&0o777;

test('static site is exactly four byte-identical files and a separate deterministic integrity manifest',t=>{
  const {root,input,output,manifest}=fixture(t);
  assertSuccess(invoke(input,output,manifest));
  assert.deepEqual(readdirSync(output).sort(),['index.html','pkg','webgpu.js']);
  assert.deepEqual(tree(output),PUBLIC);
  assert.equal(mode(output),0o755);
  assert.equal(mode(join(output,'pkg')),0o755);
  assert.equal(mode(manifest),0o644);
  const report=JSON.parse(readFileSync(manifest,'ascii'));
  assert.deepEqual(Object.keys(report),['schema','files']);
  assert.equal(report.schema,1);
  assert.deepEqual(Object.keys(report.files).sort(),PUBLIC);
  for(const [name,expected] of CONTENT){
    const target=join(output,name);
    assert.equal(mode(target),0o644);
    const bytes=readFileSync(target);
    assert.deepEqual(bytes,expected);
    assert.deepEqual(report.files[name],{bytes:bytes.length,sha256:createHash('sha256').update(bytes).digest('hex')});
    // Input permission does not propagate to the packaged browser artifact.
    assert.equal(mode(join(input,name)),0o700);
  }
  const another=join(root,'another static'), otherManifest=join(root,'another.json');
  assertSuccess(invoke(input,another,otherManifest));
  assert.deepEqual(readFileSync(otherManifest),readFileSync(manifest));
});

test('existing directories, manifest files, and dangling destination symlinks are not replaced',t=>{
  const {input,output,manifest}=fixture(t);
  mkdirSync(output);
  writeFileSync(join(output,'do-not-touch'),'old');
  assertFailure(invoke(input,output,manifest));
  assert.equal(readFileSync(join(output,'do-not-touch'),'utf8'),'old');
  absent(manifest);
  rmSync(output,{recursive:true});
  writeFileSync(manifest,'previous');
  assertFailure(invoke(input,output,manifest));
  assert.equal(readFileSync(manifest,'utf8'),'previous');
  absent(output);
  rmSync(manifest);
  for(const linked of [output,manifest]){
    symlinkSync('missing-private-target',linked);
    assertFailure(invoke(input,output,manifest));
    assert.equal(lstatSync(linked).isSymbolicLink(),true);
    rmSync(linked);
  }
});

test('artifact, source, and manifest cannot overlap even if destinations do not yet exist',t=>{
  const {root,input,output,manifest}=fixture(t);
  for(const [site,dest,report] of [
    [input,input,manifest],[input,join(input,'public'),manifest],[input,output,join(output,'manifest.json')],
    [input,output,join(input,'manifest.json')],[input,output,output],[input,root,manifest],
    [input,output,join(root,'missing-parent','manifest.json')],
  ])assertFailure(invoke(site,dest,report));
  absent(output,manifest,join(input,'public'),join(input,'manifest.json'));
});

test('required file symlinks, source directory symlinks, and symlinked parents are refused',t=>{
  const {root,input,output,manifest}=fixture(t);
  const link=join(root,'same-file'), outputLink=join(root,'fake-parent');
  const required=join(input,'pkg/radio_rust_web.js');
  renameSync(required,link);
  symlinkSync(link,required);
  assertFailure(invoke(input,output,manifest));
  absent(output,manifest);
  rmSync(required);
  renameSync(link,required);
  const symlinkInput=join(root,'linked-site');
  symlinkSync(input,symlinkInput);
  assertFailure(invoke(symlinkInput,output,manifest));
  const realPackage=join(root,'actual-pkg'), pkg=join(input,'pkg');
  renameSync(pkg,realPackage);
  symlinkSync(realPackage,pkg);
  assertFailure(invoke(input,output,manifest));
  rmSync(pkg);renameSync(realPackage,pkg);
  symlinkSync(root,outputLink);
  assertFailure(invoke(input,join(outputLink,'new-export'),manifest));
  assertFailure(invoke(input,output,join(outputLink,'new-manifest.json')));
  absent(output,manifest,join(root,'new-export'),join(root,'new-manifest.json'));
});

test('missing, empty, nonregular, oversized and invalid Wasm inputs leave no partial output',t=>{
  const {input,output,manifest}=fixture(t);
  const wasm=join(input,'pkg/radio_rust_web_bg.wasm');
  rmSync(wasm);
  assertFailure(invoke(input,output,manifest));
  absent(output,manifest);
  mkdirSync(wasm);
  assertFailure(invoke(input,output,manifest));
  absent(output,manifest);
  rmSync(wasm,{recursive:true});
  for(const bytes of [Buffer.alloc(0),Buffer.from('not Wasm'),Buffer.from([0,97,115,109,2,0,0,0])]){
    writeFileSync(wasm,bytes);
    assertFailure(invoke(input,output,manifest));
    absent(output,manifest);
  }
  writeFileSync(wasm,CONTENT.get('pkg/radio_rust_web_bg.wasm'));
  writeFileSync(join(input,'index.html'),Buffer.alloc(512*1024+1,65));
  assertFailure(invoke(input,output,manifest));
  absent(output,manifest);
});

test('path normalization never follows parent traversal and package modes are independent of caller umask',t=>{
  const {root,input,output,manifest}=fixture(t);
  mkdirSync(join(root,'unrelated'));
  assertFailure(invoke(root+'/unrelated/../locked site',output,manifest));
  absent(output,manifest);
  const result=spawnSync('bash',['-c','umask 777; exec bash "$@"','argv0',SCRIPT,input,output,manifest],
    {encoding:'utf8',timeout:5000});
  assertSuccess(result);
  assert.equal(mode(output),0o755);
  assert.equal(mode(join(output,'pkg/radio_rust_web_bg.wasm')),0o644);
  // A later invocation with only a different source mode preserves artifact semantics.
  chmodSync(join(input,'webgpu.js'),0o600);
  const second=join(root,'second'), secondReport=join(root,'second.json');
  assertSuccess(invoke(input,second,secondReport));
  assert.deepEqual(readFileSync(manifest),readFileSync(secondReport));
});
