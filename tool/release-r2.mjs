import {createHash,createHmac} from 'node:crypto';
import {readFile,realpath,stat,writeFile} from 'node:fs/promises';
import {homedir} from 'node:os';
import {isAbsolute,join,relative,sep} from 'node:path';
import {fileURLToPath} from 'node:url';
import {parseArgs,parseEnv} from 'node:util';

const repository='Glaube-TY/Reeflat';
const mirror='https://dl.reeflat.cn';
const previewKey='updates/preview/latest.json';
const previewCache='public, max-age=60, must-revalidate';
const versionCache='public, max-age=31536000, immutable';
const jsonType='application/json; charset=utf-8';
const versionPattern=/^(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})$/;
const environmentKeys=['R2_ENDPOINT','R2_BUCKET','R2_ACCESS_KEY_ID','R2_SECRET_ACCESS_KEY'];
const digest=bytes=>createHash('sha256').update(bytes).digest('hex');
const hmac=(key,value)=>createHmac('sha256',key).update(value).digest();

async function request(url,label,options={}){
 try{
  return await fetch(url,{redirect:'error',signal:AbortSignal.timeout(180000),...options});
 }catch{
  throw Error(label+': request failed');
 }
}

async function readPreview(response,label){
 if(response.status!==200){
  await response.body?.cancel();
  throw Error(label+': HTTP '+response.status);
 }
 const chunks=[];
 let size=0;
 for await(const chunk of response.body){
  size+=chunk.length;
  if(size>65536)throw Error(label+': preview exceeds 64 KiB');
  chunks.push(chunk);
 }
 return Buffer.concat(chunks,size);
}

function previewMetadata(bytes,label){
 let metadata;
 try{metadata=JSON.parse(bytes);}catch{throw Error(label+': invalid preview JSON');}
 if(typeof metadata?.version!=='string'||!versionPattern.test(metadata.version)||
    metadata.reeflat?.schema!==1||metadata.reeflat.channel!=='preview'||
    !/^[a-f0-9]{40}$/.test(metadata.reeflat.commit)){
  throw Error(label+': invalid Reeflat preview');
 }
 return metadata;
}

async function githubRelease(tag){
 const reply=await request('https://api.github.com/repos/'+repository+'/releases/tags/'+tag,'GitHub '+tag,{
  headers:{accept:'application/vnd.github+json','user-agent':'Reeflat-release-sync'}
 });
 if(reply.status!==200){
  await reply.body?.cancel();
  throw Error('GitHub '+tag+': HTTP '+reply.status);
 }
 const release=await reply.json();
 if(release.tag_name!==tag||release.draft!==false||!Array.isArray(release.assets))throw Error('Invalid published GitHub release '+tag);
 return release.assets;
}

async function releasePlan(directory){
 const preview=await readFile(join(directory,'latest.json'));
 const metadata=previewMetadata(preview,'Local manifest');
 const {version}=metadata;
 const prefix='Reeflat_'+version;
 const versionNames=[prefix+'_x64-setup.exe',prefix+'_x64-setup.exe.sig',prefix+'_x64-portable.zip',prefix+'_arm64-v8a.apk','SHA256SUMS.txt'];
 const [release,channel]=await Promise.all([githubRelease('v'+version),githubRelease('preview')]);
 const assets=[];
 for(const name of [...versionNames,'latest.json']){
  const published=(name==='latest.json'?channel:release).find(asset=>asset.name===name);
  const file=join(directory,name);
  if(!published||published.state!=='uploaded'||!Number.isSafeInteger(published.size)||published.size<1||
     published.size>256*1024*1024||(await stat(file)).size!==published.size){
   throw Error(name+': local and GitHub asset sizes differ');
  }
  const bytes=name==='latest.json'?preview:await readFile(file);
  const sha256=digest(bytes);
  if(bytes.length!==published.size||published.digest!=='sha256:'+sha256)throw Error(name+': local and GitHub SHA-256 differ');
  if(name==='latest.json'){
   const tagged=release.find(asset=>asset.name===name);
   if(tagged&&(tagged.digest!==published.digest||tagged.size!==published.size))throw Error('GitHub release and preview manifests differ');
  }
  assets.push({
   name,bytes,sha256,
   key:name==='latest.json'?previewKey:'releases/v'+version+'/'+name,
   cache:name==='latest.json'?previewCache:versionCache,
   type:name==='latest.json'?jsonType:name==='SHA256SUMS.txt'?'text/plain; charset=utf-8':'application/octet-stream'
  });
 }
 const checksum=assets.find(asset=>asset.name==='SHA256SUMS.txt');
 const sums=new Map();
 for(const line of checksum.bytes.toString('utf8').trimEnd().split(/\r?\n/)){
  const match=/^([a-f0-9]{64})  ([A-Za-z0-9._-]+)$/.exec(line);
  if(!match||sums.has(match[2]))throw Error('Invalid or duplicate SHA256SUMS.txt entry');
  sums.set(match[2],match[1]);
 }
 const checked=assets.filter(asset=>asset!==checksum);
 if(sums.size!==checked.length||checked.some(asset=>sums.get(asset.name)!==asset.sha256)){
  throw Error('SHA256SUMS.txt does not match the release');
 }
 return {assets,version,commit:metadata.reeflat.commit};
}

async function credentials(file){
 let settings=process.env;
 if(file||environmentKeys.every(key=>!settings[key])){
  const location=await realpath(file??join(homedir(),'.reeflat-release-keys','r2.env'));
  const repositoryPath=await realpath(fileURLToPath(new URL('../',import.meta.url)));
  const pathFromRepository=relative(repositoryPath,location);
  if(!isAbsolute(pathFromRepository)&&!pathFromRepository.startsWith('..'+sep)){
   throw Error('Keep the R2 environment file outside the repository');
  }
  settings=parseEnv(await readFile(location,'utf8'));
 }
 const {R2_ENDPOINT:address,R2_BUCKET:bucket,R2_ACCESS_KEY_ID:access,R2_SECRET_ACCESS_KEY:secret}=settings;
 const endpoint=URL.parse(address??'');
 if(!endpoint||endpoint.protocol!=='https:'||
    !/^[a-f0-9]{32}(?:\.(?:eu|fedramp))?\.r2\.cloudflarestorage\.com$/.test(endpoint.hostname)||
    endpoint.pathname!=='/'||endpoint.port||endpoint.username||endpoint.password||endpoint.search||endpoint.hash||
    bucket!=='reeflat-releases'||!/^[A-Za-z0-9]+$/.test(access??'')||!secret||/\s/.test(secret)){
  throw Error('Invalid R2 endpoint, Reeflat bucket or credentials');
 }
 return {endpoint,bucket,access,secret};
}

function signedRequest(configuration,method,asset,condition={}){
 const {endpoint,bucket,access,secret}=configuration;
 const path='/'+bucket+'/'+asset.key;
 const date=new Date().toISOString().replace(/[:-]|\.\d{3}/g,'');
 const day=date.slice(0,8);
 const scope=day+'/auto/s3/aws4_request';
 const payload=method==='PUT'?asset.bytes:undefined;
 const headers={
  'x-amz-date':date,
  'x-amz-content-sha256':payload?asset.sha256:digest(''),
  ...condition
 };
 if(payload){
  headers['content-type']=asset.type;
  headers['cache-control']=asset.cache;
 }
 const signed={...headers,host:endpoint.host};
 const names=Object.keys(signed).sort();
 const canonical=names.map(name=>name+':'+signed[name]+'\n').join('');
 const canonicalRequest=[method,path,'',canonical,names.join(';'),headers['x-amz-content-sha256']].join('\n');
 const signingKey=[day,'auto','s3','aws4_request'].reduce((key,part)=>hmac(key,part),'AWS4'+secret);
 const signature=hmac(signingKey,['AWS4-HMAC-SHA256',date,scope,digest(canonicalRequest)].join('\n')).toString('hex');
 headers.authorization='AWS4-HMAC-SHA256 Credential='+access+'/'+scope+',SignedHeaders='+names.join(';')+',Signature='+signature;
 return request(new URL(path,endpoint),'R2 '+asset.name,{method,headers,body:payload});
}

function cacheMatches(value,expected){
 const directives=header=>header.toLowerCase().split(',').map(item=>item.trim()).sort().join(',');
 return directives(value??'')===directives(expected);
}

async function verifyPublic(asset){
 for(const delay of [0,1000,3000,7000]){
  if(delay)await new Promise(resolve=>setTimeout(resolve,delay));
  const response=await request(mirror+'/'+asset.key,'Public '+asset.name,{headers:{'accept-encoding':'identity'}});
  if(response.status!==200){
   await response.body?.cancel();
   if(delay!==7000&&(response.status===404||response.status>=500))continue;
   throw Error('Public '+asset.name+': HTTP '+response.status);
  }
  const cacheControl=response.headers.get('cache-control');
  const contentType=response.headers.get('content-type');
  if(!cacheMatches(cacheControl,asset.cache)||asset.key===previewKey&&contentType?.toLowerCase()!==jsonType){
   await response.body?.cancel();
   throw Error('Public '+asset.name+': unexpected cache or content type');
  }
  let size=0;
  const hash=createHash('sha256');
  for await(const chunk of response.body){
   size+=chunk.length;
   if(size>asset.bytes.length)throw Error('Public '+asset.name+': object exceeds the published size');
   hash.update(chunk);
  }
  const sha256=hash.digest('hex');
  if(size!==asset.bytes.length||sha256!==asset.sha256)throw Error('Public '+asset.name+': bytes differ from GitHub');
  return {key:asset.key,status:200,size,sha256,cacheControl,contentType};
 }
}

function noDowngrade(previous,version){
 const existing=previous.version.split('.').map(Number);
 const planned=version.split('.').map(Number);
 for(let index=0;index<3;index++){
  if(existing[index]>planned[index])throw Error('R2 already serves a newer preview');
  if(existing[index]<planned[index])break;
 }
}

async function publish(plan,configuration){
 const versionAssets=plan.assets.slice(0,-1);
 const preview=plan.assets.at(-1);
 const previous=await signedRequest(configuration,'GET',preview);
 console.log('R2 preview preflight: HTTP '+previous.status);
 let condition={'if-none-match':'*'};
 let unchanged=false;
 if(previous.status===200){
  const etag=previous.headers.get('etag');
  const bytes=await readPreview(previous,'Existing R2 preview');
  if(!/^"[a-zA-Z0-9-]+"$/.test(etag??''))throw Error('Missing R2 preview ETag');
  noDowngrade(previewMetadata(bytes,'Existing R2 preview'),plan.version);
  unchanged=preview.bytes.equals(bytes)&&cacheMatches(previous.headers.get('cache-control'),preview.cache)&&
   previous.headers.get('content-type')?.toLowerCase()===preview.type;
  if(!unchanged&&process.env.AGENT_TASK_TMP){
   await writeFile(join(process.env.AGENT_TASK_TMP,'r2-previous-preview.json'),bytes,{flag:'wx'});
  }
  condition={'if-match':etag};
 }else{
  await previous.body?.cancel();
  if(previous.status!==404)throw Error('Read R2 preview: HTTP '+previous.status);
 }
 const verified=[];
 for(const asset of versionAssets){
  const result=await signedRequest(configuration,'PUT',asset,{'if-none-match':'*'});
  await result.body?.cancel();
  if(result.status!==200&&result.status!==412)throw Error('Upload '+asset.name+': HTTP '+result.status);
  verified.push(await verifyPublic(asset));
  console.log('Verified '+asset.key);
 }
 const current=(await githubRelease('preview')).find(asset=>asset.name===preview.name);
 if(current?.digest!=='sha256:'+preview.sha256||current.size!==preview.bytes.length){
  throw Error('GitHub preview changed during synchronization');
 }
 if(!unchanged){
  const result=await signedRequest(configuration,'PUT',preview,condition);
  await result.body?.cancel();
  if(result.status!==200)throw Error('Commit R2 preview: HTTP '+result.status);
 }
 verified.push(await verifyPublic(preview));
 return verified;
}

async function main(){
 const args=process.argv.slice(process.argv[2]==='--'?3:2);
 const {values,positionals}=parseArgs({args,allowPositionals:true,options:{'env-file':{type:'string'},verify:{type:'boolean'}}});
 if(positionals.length!==1)throw Error('Use node tool/release-r2.mjs -- <published-artifact-directory> [--env-file <path>] [--verify]');
 const plan=await releasePlan(positionals[0]);
 const verified=values.verify?await Promise.all(plan.assets.map(verifyPublic)):
  await publish(plan,await credentials(values['env-file']));
 console.log(JSON.stringify({version:plan.version,commit:plan.commit,objects:verified}));
}

main().catch(error=>{
 const message=error instanceof Error?error.message:'Unexpected failure';
 const sanitized=message.replace(/https?:\/\/[^\s']+/g,'[endpoint]').replace(/[a-f0-9]{32}\.r2\.cloudflarestorage\.com/gi,'[endpoint]');
 console.error('R2 mirror: '+sanitized);
 process.exitCode=1;
});
