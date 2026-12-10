// Chromium verification only. The single-run leaf is never installed or saved.
import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {createHash,X509Certificate} from 'node:crypto';
import {mkdtemp,readFile,rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {resolve} from 'node:path';

export async function ephemeralLoopbackTls(){
  const dir=await mkdtemp(resolve(tmpdir(),'radio-loopback-'));
  try{
    const keyFile=resolve(dir,'key.pem'),certFile=resolve(dir,'cert.pem');
    execFileSync('openssl',['req','-new','-newkey','rsa:2048','-x509','-sha256','-days','1',
      '-noenc','-subj','/CN=127.0.0.1','-addext','subjectAltName=IP:127.0.0.1',
      '-addext','basicConstraints=critical,CA:FALSE','-keyout',keyFile,'-out',certFile],
      {stdio:'ignore',timeout:10000});
    const config={key:await readFile(keyFile),cert:await readFile(certFile),minVersion:'TLSv1.3'};
    const leaf=new X509Certificate(config.cert);
    assert.equal(leaf.checkIP('127.0.0.1'),'127.0.0.1');
    assert.equal(leaf.ca,false);
    const pin=createHash('sha256').update(leaf.publicKey.export({format:'der',type:'spki'})).digest('base64');
    return {config,chromeFlag:'--ignore-certificate-errors-spki-list='+pin};
  }finally{await rm(dir,{recursive:true});}
}
