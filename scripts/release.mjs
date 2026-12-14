// Run from the repository root. No signing key is needed to verify or publish.
import { readFileSync, mkdirSync, writeFileSync, statSync } from 'node:fs';
import { join, basename } from 'node:path';
import { createHash, createPublicKey, verify } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { parseArgs } from 'node:util';
import assert from 'node:assert/strict';

const { values } = parseArgs({options: {
  windows: {type:'string'}, linux: {type:'string'}, android: {type:'string'},
  notes: {type:'string'}, publish: {type:'boolean'}, out: {type:'string', default:'output/release'}
}});
const config = JSON.parse(readFileSync('src-tauri/tauri.conf.json'));
const { version } = config;
assert.match(version, /^\d+\.\d+\.\d+$/);
assert.equal(version,JSON.parse(readFileSync('package.json')).version);
const repo = 'Dizory/parley', tag = 'v'+version;
const unpack = text => Buffer.from(text,'base64').toString('utf8').trim().split(/\r?\n/);
const publicKey = Buffer.from(unpack(config.plugins.updater.pubkey)[1], 'base64');
const key = createPublicKey({format:'der', type:'spki', key:Buffer.concat([
  Buffer.from('302a300506032b6570032100','hex'), publicKey.subarray(10)
])});
function verifyBundle(data, signature) {
  const [,encoded,line,global] = unpack(signature);
  const bytes = Buffer.from(encoded,'base64');
  assert.equal(bytes.length,74);
  assert.equal(bytes.subarray(0,2).toString(),'ED');
  assert.deepEqual(bytes.subarray(2,10),publicKey.subarray(2,10));
  const digest = createHash('blake2b512').update(data).digest();
  assert(verify(null,digest,key,bytes.subarray(10)), 'Invalid package signature');
  assert(line.startsWith('trusted comment: '));
  const comment = line.slice('trusted comment: '.length);
  assert(verify(null,Buffer.concat([bytes.subarray(10),Buffer.from(comment)]),key,Buffer.from(global,'base64')), 'Invalid global signature');
  assert(comment.split('\t').includes('version:'+version),'Signature version mismatch');
}

const assets = new Map(), platforms = {};
const notes = values.notes ? readFileSync(values.notes,'utf8') : 'Parley '+version;
for(const [target,file,ext] of [
  ['windows-x86_64',values.windows,'.exe'],['linux-x86_64',values.linux,'.AppImage']
]){
  if (!file) continue;
  const name=basename(file);
  assert.match(name,/^[a-zA-Z0-9._-]+$/);
  assert(name.endsWith(ext) && name.includes(version));
  const data=readFileSync(file), sig=readFileSync(file+'.sig','utf8').trim();
  verifyBundle(data,sig);
  platforms[target]={signature:sig,url:'https://github.com/'+repo+'/releases/download/'+tag+'/'+name};
  assets.set(name,data);
  assets.set(name+'.sig',Buffer.from(sig));
}
assert(Object.keys(platforms).length,'Supply at least one signed desktop installer');
if(values.android){
  assert(statSync(values.android).size>0 && values.android.endsWith('.apk'));
  const jar=process.env.APK_SIGNER_JAR;
  const certs=execFileSync(jar ? 'java' : 'apksigner',
    [...(jar ? ['-jar',jar] : []),'verify','--print-certs',values.android],{encoding:'utf8'});
  // An APK signed by a different key cannot update an existing installation.
  const fingerprints=[...certs.matchAll(/^Signer #\d+ certificate SHA-256 digest: ([0-9a-f]{64})\r?$/gm)];
  assert.deepEqual(fingerprints.map(match=>match[1]),
    ['0e83cbb8021e388c7bdba6c9ccd2f2373f472fa9585f817ad41cb865f57e6a7c'],'Unexpected APK signer');
  const info=execFileSync('aapt2',['dump','badging',values.android],{encoding:'utf8'});
  const pkg=info.split(/\r?\n/)[0];
  assert(pkg.startsWith("package: name='"+config.identifier+"' ") && pkg.includes(" versionName='"+version+"'"),'Wrong APK package or version');
  assert.match(info,/^native-code: 'arm64-v8a'\r?$/m);
  assets.set('Parley_'+version+'_arm64.apk',readFileSync(values.android));
}
// Keep latest.json byte-identical across partial uploads of the same commit.
const timestamp=execFileSync('git',['show','-s','--format=%cI','HEAD'],{encoding:'utf8'}).trim();
const manifest={version,notes,pub_date:new Date(timestamp).toISOString(),platforms};
assets.set('latest.json',Buffer.from(JSON.stringify(manifest,null,2)+'\n'));
const digest = data=>createHash('sha256').update(data).digest('hex');
const checksums = [...assets].map(([n,b])=>digest(b)+'  '+n+'\n').join('');
assets.set('SHA256SUMS',Buffer.from(checksums));
mkdirSync(values.out,{recursive:true});
for(const [name,data] of assets) writeFileSync(join(values.out,name),data);
console.log(checksums);
if(values.publish){
  const token=process.env.GH_TOKEN;
  assert(token,'GH_TOKEN required to publish');
  const git=(...args)=>execFileSync('git',args,{encoding:'utf8'}).trim();
  assert.equal(git('status','--porcelain'),'','Commit changes before publishing');
  const head=git('rev-parse','HEAD');
  const api='https://api.github.com/repos/'+repo;
  const request = async (url,method='GET',body,binary=false)=>{
    const res=await fetch(url,{method,headers:{
      Authorization:'Bearer '+token, Accept:'application/vnd.github+json',
      'Content-Type':binary?'application/octet-stream':'application/json'
    },body:binary?body:JSON.stringify(body),redirect:'error',signal:AbortSignal.timeout(180000)});
    if(!res.ok) throw Error(method+' '+url+' returned '+res.status);
    return res.json();
  };
  assert.equal((await request(api+'/commits/main')).sha,head,'Push the release commit first');
  const releases=await request(api+'/releases?per_page=100');
  const previous=releases.find(r=>!r.draft && !r.prerelease);
  for(const ext of ['.exe','.AppImage','.apk']){
    if(previous?.assets.some(asset=>asset.name.endsWith(ext)))
      assert([...assets.keys()].some(name=>name.endsWith(ext)),'Missing previously published platform '+ext);
  }
  const existing=releases.find(r=>r.tag_name===tag);
  if(existing)assert(existing.draft && existing.target_commitish===head,'Release exists or draft has a different commit');
  const release=existing??await request(api+'/releases','POST',{tag_name:tag,target_commitish:head,name:'Parley '+tag,body:notes,draft:true});
  console.log('Draft '+release.id);
  for(const a of release.assets) assert(assets.has(a.name),'Unexpected draft asset');
  for(const [name,data] of assets){
    const uploaded=release.assets.find(a=>a.name===name)??await request(
      'https://uploads.github.com/repos/'+repo+'/releases/'+release.id+'/assets?name='+encodeURIComponent(name),
      'POST',data,true);
    assert.equal(uploaded.size,data.length);
    assert.equal(uploaded.digest,'sha256:'+digest(data),'GitHub digest mismatch');
  }
  const published=await request(api+'/releases/'+release.id,'PATCH',{draft:false,make_latest:'true',body:notes});
  console.log(published.html_url);
}
