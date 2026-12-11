import {createHash,createHmac} from 'node:crypto';
import {readFile,realpath,stat} from 'node:fs/promises';
import {homedir} from 'node:os';
import {isAbsolute,join,relative,resolve,sep} from 'node:path';
import {fileURLToPath,pathToFileURL} from 'node:url';
import {parseArgs,parseEnv} from 'node:util';
import {execFileSync} from 'node:child_process';
import {compareReleaseVersions,parseReleaseVersion,releaseAssetNames} from './release-version.mjs';

const repository='Glaube-TY/Reeflat';
const mirror='https://dl.reeflat.cn';
const channelCache='public, max-age=60, must-revalidate';
const versionCache='public, max-age=31536000, immutable';
const jsonType='application/json; charset=utf-8';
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

async function readManifest(response,label){
 if(response.status!==200){
  await response.body?.cancel();
  throw Error(label+': HTTP '+response.status);
 }
 const chunks=[];
 let size=0;
 for await(const chunk of response.body){
  size+=chunk.length;
  if(size>65536)throw Error(label+': manifest exceeds 64 KiB');
  chunks.push(chunk);
 }
 return Buffer.concat(chunks,size);
}

function manifestMetadata(bytes,label){
 let metadata;
 try{metadata=JSON.parse(bytes);}catch{throw Error(label+': invalid update JSON');}
 const version=parseReleaseVersion(metadata?.version);
 if(!version||metadata.reeflat?.schema!==2||metadata.reeflat.channel!==version.channel||
    !/^[a-f0-9]{40}$/.test(metadata.reeflat.commit)){
  throw Error(label+': invalid Reeflat release manifest');
 }
 return metadata;
}

async function githubRelease(tag,latest=false){
 const path=latest?'latest':'tags/'+tag;
 const reply=await request('https://api.github.com/repos/'+repository+'/releases/'+path,'GitHub '+tag,{
  headers:{accept:'application/vnd.github+json','user-agent':'Reeflat-release-sync'}
 });
 if(reply.status!==200){
  await reply.body?.cancel();
  throw Error('GitHub '+tag+': HTTP '+reply.status);
 }
 const release=await reply.json();
 if(release.tag_name!==tag||release.draft!==false)throw Error('Invalid published GitHub release '+tag);
 return release;
}

export async function readReleaseArtifacts(directory){
 const manifest=await readFile(join(directory,'latest.json'));
 const metadata=manifestMetadata(manifest,'Local manifest');
 const {version}=metadata;
 const tag='v'+version;
 const names=releaseAssetNames(version);
 const assets=[];
 for(const name of Object.values(names)){
  const file=join(directory,name);
  const size=(await stat(file)).size;
  if(size<1||size>(name===names.manifest?65536:256*1024*1024))throw Error(name+': unexpected asset size');
  const bytes=name===names.manifest?manifest:await readFile(file);
  if(bytes.length!==size)throw Error(name+': file changed while reading');
  assets.push({
   name,bytes,sha256:digest(bytes),key:'releases/'+tag+'/'+name,cache:versionCache,
   type:name===names.manifest?jsonType:name===names.checksums?'text/plain; charset=utf-8':'application/octet-stream',
  });
 }
 const find=name=>assets.find(asset=>asset.name===name);
 const sums=new Map();
 for(const line of find(names.checksums).bytes.toString('utf8').trimEnd().split(/\r?\n/)){
  const match=/^([a-f0-9]{64})  ([A-Za-z0-9._-]+)$/.exec(line);
  if(!match||sums.has(match[2]))throw Error('Invalid or duplicate SHA256SUMS.txt entry');
  sums.set(match[2],match[1]);
 }
 const checked=assets.filter(asset=>asset.name!==names.checksums);
 if(sums.size!==checked.length||checked.some(asset=>sums.get(asset.name)!==asset.sha256)){
  throw Error('SHA256SUMS.txt does not match the release');
 }
 const githubPrefix='https://github.com/'+repository+'/releases/download/'+tag+'/';
 for(const [name,info] of [[names.setup,metadata.reeflat.windowsSetup],[names.portable,metadata.reeflat.windowsPortable],[names.apk,metadata.reeflat.android]]){
  const asset=find(name);
  if(info?.url!==githubPrefix+name||info.size!==asset.bytes.length||info.sha256!==asset.sha256)throw Error(name+': invalid manifest metadata');
 }
 const windows=metadata.platforms?.['windows-x86_64'];
 const android=metadata.reeflat.android;
 if(windows?.url!==githubPrefix+names.setup||windows.signature!==find(names.signature).bytes.toString('utf8').trim()||!windows.signature||
  android.packageId!=='app.reeflat.mobile'||android.abi!=='arm64-v8a'||android.minSdk!==24||
  !Number.isSafeInteger(android.versionCode)||android.versionCode<1||android.versionCode>2100000000){
  throw Error('Incomplete release platform metadata');
 }
 const channel=metadata.reeflat.channel;
 const active={...find(names.manifest),key:'updates/v2/'+channel+'/latest.json',cache:channelCache};
 return {assets,active,channel,version,tag,versionCode:android.versionCode,commit:metadata.reeflat.commit};
}

export function verifyGitHubAssets(plan,release){
 if(release?.tag_name!==plan.tag||release.prerelease!==(plan.channel==='preview')||
    !Array.isArray(release.assets)||release.assets.length!==plan.assets.length)throw Error('Unexpected GitHub release status or asset count');
 for(const asset of plan.assets){
  const published=release.assets.find(item=>item.name===asset.name);
  if(published?.state!=='uploaded'||published.size!==asset.bytes.length||published.digest!=='sha256:'+asset.sha256){
   throw Error(asset.name+': local and GitHub asset size or SHA-256 differ');
  }
 }
}

export async function r2Credentials(file){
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
 const active=asset.key.startsWith('updates/');
 const delays=active?[0,1000,3000,7000,15000,34000]:[0,1000,3000,7000];
 for(const delay of delays){
  if(delay)await new Promise(resolve=>setTimeout(resolve,delay));
  const response=await request(mirror+'/'+asset.key,'Public '+asset.name,{headers:{'accept-encoding':'identity'}});
  if(response.status!==200){
   await response.body?.cancel();
   if(delay!==delays.at(-1)&&(response.status===404||response.status>=500))continue;
   throw Error('Public '+asset.name+': HTTP '+response.status);
  }
  const cacheControl=response.headers.get('cache-control');
  const contentType=response.headers.get('content-type');
  if(!cacheMatches(cacheControl,asset.cache)||asset.name==='latest.json'&&contentType?.toLowerCase()!==jsonType){
   await response.body?.cancel();
   throw Error('Public '+asset.name+': unexpected cache or content type');
  }
  let size=0;
  const hash=createHash('sha256');
  for await(const chunk of response.body){
   size+=chunk.length;
   if(size>(active?65536:asset.bytes.length))throw Error('Public '+asset.name+': object exceeds the published size');
   hash.update(chunk);
  }
  const sha256=hash.digest('hex');
  if(size!==asset.bytes.length||sha256!==asset.sha256){
   if(active&&delay!==delays.at(-1))continue;
   throw Error('Public '+asset.name+': bytes differ from GitHub');
  }
  return {key:asset.key,status:200,size,sha256,cacheControl,contentType};
 }
}

export async function readR2Channel(configuration,channel){
 if(channel!=='stable'&&channel!=='preview')throw Error('Invalid update channel');
 const asset={name:'latest.json',key:'updates/v2/'+channel+'/latest.json'};
 const response=await signedRequest(configuration,'GET',asset);
 if(response.status===404){
  await response.body?.cancel();
  return null;
 }
 const etag=response.headers.get('etag');
 const bytes=await readManifest(response,'Existing R2 '+channel);
 const metadata=manifestMetadata(bytes,'Existing R2 '+channel);
 if(metadata.reeflat.channel!==channel||!/^"[a-zA-Z0-9-]+"$/.test(etag??''))throw Error('Invalid R2 channel or ETag');
 return {etag,version:metadata.version,sha256:digest(bytes)};
}

export async function stageR2Release(plan,configuration){
 const verified=[];
 for(const asset of plan.assets){
  const result=await signedRequest(configuration,'PUT',asset,{'if-none-match':'*'});
  await result.body?.cancel();
  if(result.status!==200&&result.status!==412)throw Error('Upload '+asset.name+': HTTP '+result.status);
  verified.push(await verifyPublic(asset));
  console.log('Verified '+asset.key);
 }
 return verified;
}

export async function activateR2Release(plan,configuration,expected){
 await verifyPublishedRelease(plan);
 const previous=await readR2Channel(configuration,plan.channel);
 if(previous?.version===plan.version){
  if(previous.sha256!==plan.active.sha256)throw Error('R2 channel already serves different bytes for this version');
  return verifyPublic(plan.active);
 }
 if(previous&&compareReleaseVersions(previous.version,plan.version)>0)throw Error('R2 channel already serves a newer release');
 if((previous?.etag??null)!==(expected?.etag??null))throw Error('R2 channel advanced after the release was planned');
 const condition=previous?{'if-match':previous.etag}:{'if-none-match':'*'};
 const result=await signedRequest(configuration,'PUT',plan.active,condition);
 await result.body?.cancel();
 if(result.status!==200)throw Error('Commit R2 channel: HTTP '+result.status+'; read back before retrying');
 return verifyPublic(plan.active);
}

export async function verifyPublishedRelease(plan){
 verifyGitHubAssets(plan,await githubRelease(plan.tag));
 if(plan.channel==='stable')verifyGitHubAssets(plan,await githubRelease(plan.tag,true));
}

export async function verifyR2Release(plan){
 await verifyPublishedRelease(plan);
 return Promise.all([...plan.assets,plan.active].map(verifyPublic));
}

async function main(){
 const args=process.argv.slice(process.argv[2]==='--'?3:2);
 const {values,positionals}=parseArgs({args,allowPositionals:true,options:{
  'env-file':{type:'string'},verify:{type:'boolean'},stage:{type:'boolean'},activate:{type:'boolean'},
 }});
 if(positionals.length!==1||[values.verify,values.stage,values.activate].filter(Boolean).length!==1)
  throw Error('Use node tool/release-r2.mjs -- <artifact-directory> [--env-file <path>] --stage|--activate|--verify');
 const plan=await readReleaseArtifacts(positionals[0]);
 let verified;
 if(values.verify){
  verified=await verifyR2Release(plan);
 }else{
  const configuration=await r2Credentials(values['env-file']);
  if(values.stage){
   const pages=JSON.parse(execFileSync('gh',['api','--method','GET','--paginate','--slurp','repos/'+repository+'/releases?per_page=100'],
    {encoding:'utf8',windowsHide:true,stdio:['ignore','pipe','ignore']}));
   verifyGitHubAssets(plan,pages.flat().find(item=>item.tag_name===plan.tag));
   verified=await stageR2Release(plan,configuration);
  }else{
   const expected=await readR2Channel(configuration,plan.channel);
   await Promise.all(plan.assets.map(verifyPublic));
   verified=[await activateR2Release(plan,configuration,expected)];
  }
 }
 console.log(JSON.stringify({version:plan.version,channel:plan.channel,commit:plan.commit,objects:verified}));
}

if(process.argv[1]&&pathToFileURL(resolve(process.argv[1])).href===import.meta.url)main().catch(error=>{
 const message=error instanceof Error?error.message:'Unexpected failure';
 const sanitized=message.replace(/https?:\/\/[^\s']+/g,'[endpoint]').replace(/[a-f0-9]{32}\.r2\.cloudflarestorage\.com/gi,'[endpoint]');
 console.error('R2 mirror: '+sanitized);
 process.exitCode=1;
});
