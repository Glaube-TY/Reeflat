import {execFileSync} from 'node:child_process';
import {releaseJournal,retryRead} from './release-transaction.mjs';
import {join} from 'node:path';
import {activateR2Release,stageR2Release,missingReleaseAssets,verifyGitHubAssets,verifyR2Release} from './release-r2.mjs';
import {compareReleaseVersions,parseReleaseVersion} from './release-version.mjs';
import {pruneR2} from './release-retention.mjs';

export const repository='Glaube-TY/Reeflat';

export function gh(args){
 try{
  return execFileSync('gh',args,{encoding:'utf8',windowsHide:true,stdio:['ignore','pipe','pipe'],timeout:args[1]==='upload'?900000:180000,maxBuffer:16*1024*1024}).trimEnd();
 }catch(error){
  const detail=String(error.stderr);
  const status=Number(/HTTP (\d{3})\b/i.exec(detail)?.[1]);
  const unknown=!status&&/timeout|timed out|connection reset|EOF|TLS handshake|broken pipe|network is unreachable/i.test(detail);
  const failure=Error('GitHub command failed: '+args[0]+(args[0]==='release'?' '+args[1]:'')+(status?' HTTP '+status:''));
  throw Object.assign(failure,{status,code:unknown?'ECONNRESET':error.code,unknown});
 }
}

export function githubReleases(){
 const path='repos/'+repository+'/releases?per_page=100';
 return JSON.parse(gh(['api','--hostname','github.com','--method','GET','--paginate','--slurp',path])).flat();
}

function gitHubTarget(){
 return ['--repo','github.com/'+repository];
}

function gitHubRelease(tag){
 const matches=githubReleases().filter(release=>release.tag_name===tag);
 if(matches.length>1)throw Error('GitHub reported multiple releases for '+tag);
 return matches[0];
}

export {missingReleaseAssets};

const destination={
 read:gitHubRelease,
 create(plan,notesFile){
  gh(['release','create',plan.tag,'--verify-tag','--draft','--latest=false',
   '--prerelease='+(plan.channel==='preview'),'--title',plan.title,'--notes-file',notesFile,...gitHubTarget()]);
 },
 upload(tag,directory,name){
  gh(['release','upload',tag,join(directory,name),...gitHubTarget()]);
 },
 async checkLatest(plan){
  const published=(await retryRead('GitHub releases',githubReleases)).filter(item=>!item.draft&&item.tag_name?.startsWith('v'));
  if(published.some(item=>{
   const version=item.tag_name.slice(1);
   return parseReleaseVersion(version)?.channel===plan.channel&&compareReleaseVersions(version,plan.version)>0;
  }))throw Error('A newer release became public while staging this release');
 },
 publish(plan){
  gh(['release','edit',plan.tag,'--draft=false','--prerelease='+(plan.channel==='preview'),
   '--latest='+(plan.channel==='stable'),...gitHubTarget()]);
 },
 stage:stageR2Release,
 activate:activateR2Release,
 verify:verifyR2Release,
 prune:pruneR2,
};

async function readPublication(plan,artifacts,remote,step){
 return retryRead('GitHub release '+plan.tag+' ('+step+'). Check GitHub before using --resume '+plan.tag,async()=>{
  const release=await remote.read(plan.tag);
  if(!release){
   if(step==='initial'&&plan.draftId==null&&plan.phase!=='draft-requested')return null;
   return;
  }
  if(!Number.isSafeInteger(release.id)||release.id<=0||plan.draftId!=null&&plan.draftId!==release.id||
     typeof release.draft!=='boolean'||release.name!==plan.title||release.body?.trim()!==plan.notes){
   throw Error('GitHub release differs from the approved plan');
  }
  if(plan.phase==='draft-requested'&&plan.draftId==null&&!release.draft)throw Error('Expected a GitHub draft');
  const missing=missingReleaseAssets(artifacts,release);
  if(!missing||!release.draft&&missing.length)return;
  if(plan.intents.some(entry=>entry.operation.startsWith('github.upload:')&&missing.includes(entry.expected.name)))return;
  if(step==='initial'||step==='uploaded')return release;
  if(missing.length||release.draft)return;
  verifyGitHubAssets(artifacts,release);
  return release;
 });
}

export async function publishArtifacts(plan,artifacts,directory,notesFile,configuration,save,remote=destination){
 const manifest=artifacts.assets.find(asset=>asset.name==='latest.json');
 if(!manifest||manifest.sha256!==artifacts.active.sha256||!manifest.bytes.equals(artifacts.active.bytes)){
  throw Error('R2 and GitHub release manifests differ');
 }
 const journal=releaseJournal(plan,save);
 const read=step=>readPublication(plan,artifacts,remote,step);
 let release=await read('initial');
 if(!release||plan.phase==='draft-requested'&&plan.draftId==null){
  const requested=plan.phase==='draft-requested';
  plan.phase='draft-requested';
  release=await journal('github.create',{absent:plan.tag},()=>requested?undefined:remote.create(plan,notesFile),async()=>{
   const draft=release??await read('initial');
   plan.draftId=draft.id;
   return draft;
  });
 }
 plan.draftId=release.id;
 await save();
 for(const {name,sha256} of artifacts.assets){
  const operation='github.upload:'+name;
  const known=plan.intents.find(entry=>entry.operation===operation);
  if(known?.confirmedAt||!known&&release.assets.some(asset=>asset.name===name))continue;
  if(!known&&!release.draft)throw Error('Cannot upload to a published release');
  release=await journal(operation,{draftId:release.id,name,sha256},
   ()=>remote.upload(plan.tag,directory,name),()=>read('uploaded'));
 }
 verifyGitHubAssets(artifacts,release);
 await remote.stage(artifacts,configuration,journal);
 plan.phase='mirrored';
 await save();
 if(release.draft||plan.intents.some(entry=>entry.operation==='github.publish')){
  if(release.draft)await remote.checkLatest?.(plan);
  await journal('github.publish',{draftId:release.id},()=>remote.publish(plan),()=>read('published'));
 }
 plan.phase='github-published';
 await save();
 await remote.activate(artifacts,configuration,plan.previousChannel,journal);
 const proof=await remote.verify(artifacts);
 if(!proof||plan.keep!==undefined&&(!Array.isArray(proof)||proof.length!==artifacts.assets.length+1||
    proof.some(object=>object.status!==200)))throw Error('Incomplete public verification');
 plan.phase='verified';
 await save();
 if(plan.keep!==undefined)await remote.prune(plan,configuration,save,{published:artifacts});
 return proof;
}
