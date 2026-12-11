import {execFileSync} from 'node:child_process';
import {join} from 'node:path';
import {activateR2Release,stageR2Release,verifyGitHubAssets,verifyR2Release} from './release-r2.mjs';
import {compareReleaseVersions,parseReleaseVersion} from './release-version.mjs';

export const repository='Glaube-TY/Reeflat';

export function gh(args){
 try{
  return execFileSync('gh',args,{encoding:'utf8',windowsHide:true,stdio:['ignore','pipe','pipe'],maxBuffer:16*1024*1024}).trimEnd();
 }catch{
  throw Error('GitHub command failed: '+args[0]+(args[0]==='release'?' '+args[1]:''));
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

export function missingReleaseAssets(artifacts,release){
 if(release.tag_name!==artifacts.tag||release.prerelease!==(artifacts.channel==='preview')||!Array.isArray(release.assets)){
  throw Error('GitHub release metadata differs from the plan');
 }
 const existing=new Set();
 for(const asset of release.assets){
  const planned=artifacts.assets.find(file=>file.name===asset.name);
  if(!planned||existing.has(asset.name)||asset.state!=='uploaded'||
      asset.size!==planned.bytes.length||asset.digest!=='sha256:'+planned.sha256){
   throw Error('Conflicting GitHub asset: '+asset.name);
  }
  existing.add(asset.name);
 }
 return artifacts.assets.filter(asset=>!existing.has(asset.name)).map(asset=>asset.name);
}

const destination={
 read:gitHubRelease,
 create(plan,notesFile){
  gh(['release','create',plan.tag,'--verify-tag','--draft','--latest=false',
   '--prerelease='+(plan.channel==='preview'),'--title',plan.title,'--notes-file',notesFile,...gitHubTarget()]);
 },
 upload(tag,directory,names){
  gh(['release','upload',tag,...names.map(name=>join(directory,name)),...gitHubTarget()]);
 },
 publish(plan){
  const published=githubReleases().filter(item=>!item.draft&&item.tag_name?.startsWith('v'));
  if(published.some(item=>{
   const version=item.tag_name.slice(1);
   return parseReleaseVersion(version)?.channel===plan.channel&&compareReleaseVersions(version,plan.version)>0;
  }))throw Error('A newer release became public while staging this release');
  gh(['release','edit',plan.tag,'--draft=false','--prerelease='+(plan.channel==='preview'),
   '--latest='+(plan.channel==='stable'),...gitHubTarget()]);
 },
 stage:stageR2Release,
 activate:activateR2Release,
 verify:verifyR2Release,
};

export async function publishArtifacts(plan,artifacts,directory,notesFile,configuration,save,remote=destination){
 let release=remote.read(plan.tag);
 if(!release){
  if(plan.draftId)throw Error('The saved GitHub release is missing');
  remote.create(plan,notesFile);
  release=remote.read(plan.tag);
  if(!release?.draft)throw Error('GitHub draft creation could not be verified');
 }
 if(!Number.isSafeInteger(release.id)||plan.draftId&&plan.draftId!==release.id||
    release.name!==plan.title||release.body?.trim()!==plan.notes){
  throw Error('GitHub release differs from the approved plan');
 }
 plan.draftId=release.id;
 await save();
 const missing=missingReleaseAssets(artifacts,release);
 if(missing.length){
  if(!release.draft)throw Error('Published release is missing planned assets');
  remote.upload(plan.tag,directory,missing);
 }
 release=remote.read(plan.tag);
 if(release?.id!==plan.draftId)throw Error('GitHub draft changed during upload');
 verifyGitHubAssets(artifacts,release);
 await remote.stage(artifacts,configuration);
 plan.phase='mirrored';
 await save();
 if(release.draft)remote.publish(plan);
 release=remote.read(plan.tag);
 if(release?.id!==plan.draftId||release.draft!==false)throw Error('GitHub publish could not be verified');
 verifyGitHubAssets(artifacts,release);
 plan.phase='github-published';
 await save();
 await remote.activate(artifacts,configuration,plan.previousChannel);
 const proof=await remote.verify(artifacts);
 plan.phase='verified';
 await save();
 return proof;
}
