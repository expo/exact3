import {test, expect} from 'bun:test';
import {mkdtempSync,readFileSync,rmSync,writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {parseExactJson,readManifest,validate} from '../../tools/browser/app.mjs';

const schema=parseExactJson(readFileSync(new URL('../../tools/browser/app.schema.json',import.meta.url),'utf8'));
test('manifest schema accepts content pins and refuses seeded malformed pins',()=>{
  const base={name:'Hello',app:{id:'com.exact.hello',name:'Hello'}};
  expect(validate(base,schema,'',schema)).toEqual([]);
  for(const digit of '0123456789abcdef'){
    expect(validate({...base,toolchain:'sha256:'+digit.repeat(64)},schema,'',schema)).toEqual([]);
  }
  for(const toolchain of [null,3,{},'sha256:short','sha256:'+'A'.repeat(64),'sha256:'+'0'.repeat(65),'0'.repeat(64)]){
    expect(validate({...base,toolchain},schema,'',schema).some(x=>x.includes('toolchain'))).toBe(true);
  }
});

test('a pin and its accepted head pass the same manifest validation as a legacy pin',()=>{
  const base={name:'Hello',app:{id:'com.exact.hello',name:'Hello'},toolchain:'sha256:'+'a'.repeat(64)};
  const head_sha256='b'.repeat(64);
  expect(validate({...base,toolchainRelease:{sequence:2,head_sha256}},schema,'',schema)).toEqual([]);
  for(const toolchainRelease of [{sequence:0,head_sha256},{sequence:2,head_sha256:'bad'},{sequence:2},null]){
    expect(validate({...base,toolchainRelease},schema,'',schema).some(x=>x.includes('toolchainRelease'))).toBe(true);
  }
});

test('the receipts and trust stamp the updater writes pass, and seeded malformed ones are refused at their key',()=>{
  const base={name:'Hello',app:{id:'com.exact.hello',name:'Hello'},toolchain:'sha256:'+'a'.repeat(64)};
  const receipt=(sequence,signed_at)=>({sequence,head_sha256:'b'.repeat(64),signed_at});
  const written={...base,toolchainRelease:receipt(1,1765000000),toolchainVerifiedRelease:receipt(2,1765003600),toolchainTrustMigrated:true};
  expect(validate(written,schema,'',schema)).toEqual([]);
  expect(validate({...written,toolchainRelease:receipt(1,null),toolchainVerifiedRelease:receipt(2,null)},schema,'',schema)).toEqual([]);
  for(const [seed,key] of [
    [{toolchainRelease:receipt(1,-1)},'toolchainRelease.signed_at'],
    [{toolchainRelease:receipt(1,1.5)},'toolchainRelease.signed_at'],
    [{toolchainVerifiedRelease:receipt(2,'1')},'toolchainVerifiedRelease.signed_at'],
    [{toolchainVerifiedRelease:receipt(0,1)},'toolchainVerifiedRelease.sequence'],
    [{toolchainVerifiedRelease:{...receipt(2,1),signature:'c'.repeat(128)}},'toolchainVerifiedRelease.signature'],
    [{toolchainVerifiedRelease:{...receipt(2,1),constructor:{}}},'toolchainVerifiedRelease.constructor'],
    [{toolchainTrustMigrated:'true'},'toolchainTrustMigrated'],
  ]){
    const problems=validate({...written,...seed},schema,'',schema);
    expect(problems.some(x=>x.startsWith(`${key}:`))).toBe(true);
  }
  // A required key is an own member too: `constructor` is not present in `{}`.
  expect(validate({},{type:'object',required:['constructor']},'',{})).toEqual(['(root): missing required "constructor"']);
});

test('u64 bounds are checked from the text of app.json, where the maximum and the next integer share a double',()=>{
  const dir=mkdtempSync(join(tmpdir(),'pin-'));
  const read=(sequence,signed_at)=>{
    const receipt=`{"sequence":${sequence},"head_sha256":"${'b'.repeat(64)}","signed_at":${signed_at}}`;
    const app=`{"name":"Hello","app":{"id":"com.exact.hello","name":"Hello"},"toolchain":"sha256:${'a'.repeat(64)}"`;
    writeFileSync(join(dir,'app.json'),`${app},"toolchainRelease":${receipt},"toolchainVerifiedRelease":${receipt}}`);
    try { return readManifest(dir,'hello',undefined,null) && ''; } catch (error) { return error.message; }
  };
  try {
    const [max,over]=['18446744073709551615','18446744073709551616'];
    expect(read(max,max)).toBe('');
    expect(read(max,'null')).toBe('');
    for(const [sequence,signed_at,key] of [[over,max,'sequence'],[max,over,'signed_at']]){
      const message=read(sequence,signed_at);
      for(const receipt of ['toolchainRelease','toolchainVerifiedRelease']){
        expect(message).toContain(`${receipt}.${key}: outside the allowed numeric range`);
      }
    }
  } finally { rmSync(dir,{recursive:true}); }
});
