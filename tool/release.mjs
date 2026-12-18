import {execFileSync,spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {mkdir,mkdtemp,readFile,rename,unlink,writeFile} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {basename,join,resolve} from 'node:path';
import {createInterface} from 'node:readline/promises';
import {stdin,stdout} from 'node:process';
import {fileURLToPath,pathToFileURL} from 'node:url';
import {parseArgs} from 'node:util';
import {appVersion,appVersionFiles,confirmVersion,projectAppVersion,showProjections} from './app-version.mjs';
import {releaseJournal,retryRead} from './release-transaction.mjs';
import {gh,githubReleases,publishArtifacts,repository} from './release-publication.mjs';
import {activeReleaseKey} from './release-format.mjs';
import {readR2Channel,readReleaseArtifacts,r2Credentials} from './release-r2.mjs';
import {inspectRetention,pruneR2,retentionCount} from './release-retention.mjs';
import {buildReleasePackages,releaseSigning,verifyReleaseSignatures} from './release-signing.mjs';
import {compareReleaseVersions,parseReleaseVersion,releaseAssetNames} from './release-version.mjs';

const root=fileURLToPath(new URL('../',import.meta.url));
const staging=join(root,'build/release-staging');
const commitPattern=/^[0-9a-f]{40}$/;
const digest=text=>createHash('sha256').update(text).digest('hex');
const readJSON=async path=>JSON.parse(await readFile(path,'utf8'));
const git=(...args)=>execFileSync('git',['--no-optional-locks',...args],
 {cwd:root,encoding:'utf8',stdio:['ignore','pipe','pipe'],windowsHide:true,timeout:180000,maxBuffer:8*1024*1024});
const normalize=text=>text.replaceAll('\r\n','\n');

function gitEnvironment(){
 if(git('branch','--show-current').trim()!=='main')throw Error('Switch to main before releasing');
 const origin=git('remote','get-url','--push','origin').trim();
 if(!/^(?:https:\/\/github\.com\/|git@github\.com:|ssh:\/\/git@github\.com\/)Glaube-TY\/Reeflat(?:\.git)?$/i.test(origin)){
  throw Error('Origin does not point to the Reeflat release repository');
 }
 const access=JSON.parse(gh(['api','--hostname','github.com','repos/'+repository,'--jq','{private,push:.permissions.push}']));
 if(access.private!==false||access.push!==true)throw Error('GitHub release access is unavailable');
}

function snapshotRefs(remote=false){
 const output=remote?git('ls-remote','origin','refs/heads/main','refs/tags/v*'):
  git('show-ref','--head','--dereference');
 return new Map(output.trimEnd().split('\n').filter(Boolean).map(row=>{
  const [sha,ref]=row.trim().split(/\s+/,2);
  return [ref,sha];
 }));
}

function tagCommit(refs,tag){
 const ref='refs/tags/'+tag;
 return refs.get(ref+'^{}')??refs.get(ref);
}

function publishedVersions(remote,excluded){
 const versions=[];
 for(const [ref,object] of remote){
  const tag=ref.slice('refs/tags/'.length);
  const version=tag.slice(1);
  const parsed=parseReleaseVersion(version);
  if(!ref.startsWith('refs/tags/v')||!parsed||tag===excluded)continue;
  const revision=tagCommit(remote,tag)??object;
  let previous;
  try{previous=JSON.parse(git('show',revision+':tool/app-version.json'));}
  catch{
   previous=JSON.parse(gh(['api','--hostname','github.com',
    'repos/'+repository+'/contents/tool/app-version.json?ref='+revision,'-H','Accept: application/vnd.github.raw+json']));
  }
  if(previous.version!==version||!Number.isSafeInteger(previous.androidVersionCode)||
      previous.androidVersionCode<1||previous.androidVersionCode>2100000000)throw Error('Invalid Android version code in '+tag);
  versions.push({version,channel:parsed.channel,code:previous.androidVersionCode});
 }
 return versions;
}

function nextVersion(base,part,channel){
 const parsed=parseReleaseVersion(base);
 const [major,minor,patch,rc]=parsed.parts;
 if(part==='candidate'&&parsed.channel==='preview'){
  return major+'.'+minor+'.'+patch+(channel==='preview'?'-rc.'+(rc+1):'');
 }
 const versions={patch:[major,minor,patch+1],minor:[major,minor+1,0],major:[major+1,0,0]};
 return versions[part].join('.')+(channel==='preview'?'-rc.1':'');
}

function newestVersion(versions,channel){
 return versions.filter(item=>item.channel===channel).map(item=>item.version)
  .sort(compareReleaseVersions).at(-1);
}

function checkCandidate(version,channel,versionCode,versions,previousChannel){
 if(parseReleaseVersion(version)?.channel!==channel)throw Error('Use X.Y.Z for stable or X.Y.Z-rc.N for preview');
 if(versions.some(item=>(item.channel===channel||channel==='preview'&&item.channel==='stable')&&
    compareReleaseVersions(version,item.version)<=0))throw Error('Release version must advance its channel and previews must be above stable');
 if(!Number.isSafeInteger(versionCode)||versionCode>2100000000||
   versionCode<=Math.max(0,...versions.map(item=>item.code)))throw Error('Android versionCode must advance across both channels');
 if(previousChannel&&compareReleaseVersions(version,previousChannel.version)<=0)throw Error('R2 already serves this or a newer version in this channel');
}

function releaseNotes(text){
 const notes=normalize(text).trim();
 if(!notes||Buffer.byteLength(notes)>16000||/[\0]|抢先版/.test(notes))throw Error('Provide current public release notes of at most 16 KiB');
 return notes;
}

async function editNotes(prompt,base,version){
 const history=git('log','--format=- %s','--max-count=25',...(base?[base+'..HEAD']:[])).trim();
 const workspace=await mkdtemp(join(process.env.AGENT_TASK_TMP??tmpdir(),'reeflat-notes-'));
 const filename=join(workspace,'release-notes.md');
 try{
  await writeFile(filename,history||'- Reeflat '+version,{flag:'wx'});
  const editor=process.env.REEFLAT_RELEASE_EDITOR??process.env.GIT_EDITOR??process.env.EDITOR??'notepad.exe';
  const [executable,...args]=(editor.match(/"[^"]+"|[^\s"]+/g)??[]).map(part=>part.replace(/^"|"$/g,''));
  if(!executable)throw Error('Configure a release notes editor');
  if(/^code(?:-insiders)?(?:\.exe)?$/i.test(basename(executable))&&!args.includes('--wait'))args.push('--wait');
  prompt.pause();
  try{
   const editorResult=spawnSync(executable,[...args,filename],{stdio:'inherit'});
   if(editorResult.status!==0)throw Error('Release notes editor failed');
  }finally{
   prompt.resume();
  }
  await prompt.question('Save the release notes, then press Enter to continue. ');
  return releaseNotes(await readFile(filename,'utf8'));
 }finally{
  await unlink(filename).catch(error=>{if(error.code!=='ENOENT')throw error;});
 }
}

async function selectVersion(request,prompt,versions){
 const channel=request.channel??(prompt?(await prompt.question('Channel [stable/preview] (stable): ')).trim()||'stable':'stable');
 if(channel!=='stable'&&channel!=='preview')throw Error('Choose stable or preview');
 const previous=newestVersion(versions,channel);
 const base=previous??appVersion.version;
 if(request.version)return {channel,version:request.version,previous};
 if(!prompt)return {channel,version:nextVersion(base,'patch',channel),previous};
 const choices=['patch','minor','major'];
 if(parseReleaseVersion(base).channel==='preview')choices.push('candidate');
 else if(channel==='preview')choices.push('candidate');
 const candidates=choices.map(part=>part==='candidate'&&parseReleaseVersion(base).channel!=='preview'
  ?nextVersion(base,'patch',channel):nextVersion(base,part,channel));
 for(let index=0;index<choices.length;index++)console.log((index+1)+'. '+choices[index]+' '+candidates[index]);
 console.log('m. Enter a version\n0. Cancel');
 const choice=(await prompt.question('Version (0): ')).trim();
 if(!choice||choice==='0')return null;
 if(choice==='m')return {channel,version:(await prompt.question('Version: ')).trim(),previous};
 const version=candidates[Number(choice)-1];
 if(!version)throw Error('Unknown version choice');
 return {channel,version,previous};
}

function existingGitHubRelease(tag){
 return githubReleases().some(item=>item.tag_name===tag);
}

function savePlan(directory,plan){
 const pending=join(directory,'plan-'+process.pid+'.tmp');
 return writeFile(pending,JSON.stringify(plan,null,2)+'\n',{flag:'wx',flush:true}).then(()=>rename(pending,join(directory,'plan.json')));
}

function readHead(){
 return git('rev-parse','HEAD').trim();
}

function cleanWorktree(){
 return git('status','--porcelain=v1','--untracked-files=all','-z')==='';
}

function versionCommitSubject(plan){
 return 'release: '+plan.tag+(plan.summary?' - '+plan.summary:'');
}

export function confirmRelease(plan,request){
 confirmVersion(plan,request);
 if(!commitPattern.test(plan.base)||request['confirm-base']!==plan.base)throw Error('Supply --confirm-base with the approved full commit SHA');
}

async function releaseCommit(plan,write,request){
 if(write)confirmRelease(plan,request);
 const head=readHead();
 const originals=new Map(appVersionFiles.map(name=>[name,git('show',plan.base+':'+name)]));
 const projections=[];
 const expected=new Map(appVersionFiles.map(name=>[name,projectAppVersion(name,originals.get(name),plan,projections)]));
 if(plan.androidVersionCode<=JSON.parse(originals.get('tool/app-version.json')).androidVersionCode)throw Error('Android versionCode must advance from the approved base');
 if(!write)showProjections(projections);
 const matches=(name,text)=>normalize(text)===normalize(expected.get(name));
 if(head!==plan.base){
  if(!cleanWorktree()||(plan.revision&&plan.revision!==head)||git('rev-parse','HEAD^').trim()!==plan.base||
    git('log','-1','--format=%s').trimEnd()!==versionCommitSubject(plan)||
    git('diff','--name-only',plan.base,head,'-z').split('\0').some(name=>name&&!expected.has(name))||
    appVersionFiles.some(name=>!matches(name,git('show',head+':'+name)))){
   throw Error('HEAD does not match the saved release commit');
  }
  return head;
 }
 if(plan.revision)throw Error('The release commit is missing from main');
 const changes=git('status','--porcelain=v1','--untracked-files=all','-z').split('\0').filter(Boolean);
 for(const record of changes){
  const name=record.slice(3);
  if(!/^[ M]{2} /.test(record)||!expected.has(name))throw Error('Unrelated worktree changes block the release');
  const contents=await readFile(join(root,name),'utf8');
  const staged=git('show',':'+name);
  if(![contents,staged].every(text=>matches(name,text)||normalize(text)===normalize(originals.get(name)))){
   throw Error('Release projection contains unrelated edits: '+name);
  }
 }
 if(!write)return null;
 if(readHead()!==plan.base)throw Error('Release baseline changed');
 for(const name of appVersionFiles){
  const file=join(root,name);
  const current=await readFile(file,'utf8');
  const projection=projectAppVersion(name,current,plan);
  if(current!==projection)await writeFile(file,projection,'utf8');
 }
 execFileSync(process.execPath,['tool/app-version.mjs','--check'],{cwd:root,windowsHide:true});
 git('add','--',...appVersionFiles);
 if(git('diff','--cached','--name-only','-z').split('\0').some(name=>name&&!expected.has(name))||
    appVersionFiles.some(name=>!matches(name,git('show',':'+name))))throw Error('Unexpected staged release projection');
 if(readHead()!==plan.base)throw Error('Release baseline changed');
 git('commit','-m',versionCommitSubject(plan));
 const committed=readHead();
 if(!cleanWorktree())throw Error('Release commit left a dirty worktree');
 return committed;
}

const remoteRefs=()=>retryRead('origin refs',()=>snapshotRefs(true));

async function pushRelease(plan,save){
 const remote=await remoteRefs();
 checkCandidate(plan.version,plan.channel,plan.androidVersionCode,publishedVersions(remote,plan.tag));
 const local=snapshotRefs();
 const remoteTag=tagCommit(remote,plan.tag);
 const localTag=tagCommit(local,plan.tag);
 const main=remote.get('refs/heads/main');
 if(![plan.base,plan.revision].includes(main)||remoteTag&&remoteTag!==plan.revision||
    localTag&&localTag!==plan.revision||readHead()!==plan.revision||!cleanWorktree())throw Error('Git refs changed during the release');
 if(!localTag)git('tag','-a',plan.tag,plan.revision,'-m',plan.title);
 await releaseJournal(plan,save)('git.push',{main,remoteTag:remoteTag??null},()=>{
  if(main===plan.revision&&remoteTag)return;
  try{git('push','--atomic','origin',plan.revision+':refs/heads/main','refs/tags/'+plan.tag);}
  catch{throw Object.assign(Error('Cannot confirm atomic push'),{unknown:true});}
 },()=>retryRead('release refs on origin',()=>{
  const observed=snapshotRefs(true);
  const head=observed.get('refs/heads/main'),tag=tagCommit(observed,plan.tag);
  if(head===plan.revision&&tag===plan.revision)return true;
  if(head!==plan.base&&head!==plan.revision||tag&&tag!==plan.revision)throw Error('Conflicting refs on origin');
 }));
}

function inventory(artifacts){
 return artifacts.assets.map(asset=>({name:asset.name,size:asset.bytes.length,sha256:asset.sha256}));
}

async function checkedArtifacts(directory,plan){
 if(!/^assets-[A-Za-z0-9]+$/.test(plan.artifactDirectory??''))throw Error('Invalid saved asset directory');
 const artifacts=await readReleaseArtifacts(join(directory,plan.artifactDirectory));
 if(artifacts.tag!==plan.tag||artifacts.commit!==plan.revision||artifacts.channel!==plan.channel||
    artifacts.versionCode!==plan.androidVersionCode||JSON.stringify(plan.assets)!==JSON.stringify(inventory(artifacts))){
  throw Error('Saved release assets differ from signed inventory');
 }
 const metadata=JSON.parse(artifacts.active.bytes);
 if(metadata.reeflat.sourceDirty!==false||metadata.reeflat.androidVersionCode!==plan.androidVersionCode)throw Error('Invalid release build provenance');
 if(metadata.notes!==plan.notes)throw Error('Saved release notes differ from the manifest');
 return artifacts;
}

function validateSavedPlan(plan,tag){
 if(plan.keep!==undefined&&retentionCount(plan.keep)!==plan.keep)throw Error('Invalid saved retention policy');
 if(plan.format!==1||plan.tag!==tag||'v'+plan.version!==tag||parseReleaseVersion(plan.version)?.channel!==plan.channel||
    !commitPattern.test(plan.base)||plan.revision!==null&&!commitPattern.test(plan.revision)||
    typeof plan.title!=='string'||typeof plan.summary!=='string'||typeof plan.notes!=='string'||digest(plan.notes)!==plan.notesHash||
    plan.title!=='Reeflat '+plan.version+(plan.summary?' · '+plan.summary:'')){
  throw Error('Saved release plan is invalid');
 }
}

async function execute(plan,directory,signing,configuration,request){
 plan.revision=await releaseCommit(plan,true,request);
 await savePlan(directory,plan);
 const notesFile=join(directory,'release-notes.md');
 try{await writeFile(notesFile,plan.notes+'\n',{flag:'wx'});}
 catch(error){
  if(error.code!=='EEXIST'||await readFile(notesFile,'utf8')!==plan.notes+'\n')throw error;
 }
 if(!plan.assets){
  if(tagCommit(await remoteRefs(),plan.tag)||await retryRead('GitHub release',()=>existingGitHubRelease(plan.tag)))throw Error('Public release exists without a saved asset inventory');
  buildReleasePackages(signing);
  const stage=await mkdtemp(join(directory,'assets-'));
  execFileSync(process.execPath,['tool/release-manifest.mjs','build/windows-release','build/android-release',
   join(stage,'latest.json'),notesFile],{cwd:root,windowsHide:true,stdio:['ignore','pipe','pipe']});
  await verifyReleaseSignatures(stage,plan.version,signing);
  plan.artifactDirectory=basename(stage);
  plan.assets=inventory(await readReleaseArtifacts(stage));
  plan.phase='signed';
  await savePlan(directory,plan);
 }
 const artifacts=await checkedArtifacts(directory,plan);
 await pushRelease(plan,()=>savePlan(directory,plan));
 const proof=await publishArtifacts(plan,artifacts,join(directory,plan.artifactDirectory),notesFile,configuration,()=>savePlan(directory,plan));
 console.log(JSON.stringify({tag:plan.tag,channel:plan.channel,commit:plan.revision,objects:proof,retention:plan.retention},null,2));
}

async function withReleaseLock(tag,work){
 await mkdir(staging,{recursive:true});
 const lock=join(staging,'release.lock');
 await writeFile(lock,JSON.stringify({pid:process.pid,tag})+'\n',{flag:'wx'});
 try{return await work();}
 finally{await unlink(lock);}
}

async function cleanup(request,keep){
 const channel=request.channel??'stable';
 if(!['stable','preview'].includes(channel)||request.publish||
    [request.version,request.summary,request['notes-file'],request.resume].some(value=>value!==undefined)||
    request.apply!==undefined&&(request['dry-run']||!/^[a-f0-9]{64}$/.test(request.apply))){
  throw Error('Use --prune-r2 [--channel stable|preview] [--keep N] [--dry-run | --apply <fingerprint>]');
 }
 const configuration=await r2Credentials();
 if(!request.apply){
  const result=await inspectRetention(configuration,channel,keep);
  console.log(JSON.stringify({dryRun:true,...result,deleted:0,freedBytes:0},null,2));
  return;
 }
 const plan={tag:'prune-'+channel,channel,keep,revision:request.apply};
 await withReleaseLock(plan.tag,async()=>{
  const directory=await mkdtemp(join(staging,plan.tag+'-'));
  console.log('R2 cleanup journal: build/release-staging/'+basename(directory)+'/plan.json');
  await pruneR2(plan,configuration,()=>savePlan(directory,plan),{approval:request.apply});
  console.log(JSON.stringify(plan.retention,null,2));
 });
}

export async function main(args=process.argv.slice(2)){
 const {values:request}=parseArgs({args,options:{
  channel:{type:'string'},version:{type:'string'},summary:{type:'string'},'notes-file':{type:'string'},
  'confirm-version':{type:'string'},'confirm-android-code':{type:'string'},'confirm-base':{type:'string'},
  'dry-run':{type:'boolean'},publish:{type:'boolean'},resume:{type:'string'},
  keep:{type:'string'},'prune-r2':{type:'boolean'},apply:{type:'string'},
 }});
 const keep=retentionCount(request.keep);
 if(request['prune-r2'])return cleanup(request,keep);
 if(request.apply!==undefined)throw Error('--apply requires --prune-r2');
 if(request['dry-run']&&request.publish||request.resume&&[request.channel,request.version,request.summary,request['notes-file'],request.keep].some(value=>value!==undefined)){
  throw Error('Dry-run cannot publish and resume uses the existing plan');
 }
 if(request.resume&&(!request.resume.startsWith('v')||!parseReleaseVersion(request.resume.slice(1))))throw Error('Use --resume v<version>');
 const prompt=stdin.isTTY&&stdout.isTTY&&!request.publish?createInterface({input:stdin,output:stdout}):null;
 try{
  if(!prompt&&!request.publish&&!request['dry-run'])throw Error('Non-interactive release requires --publish');
  if(!prompt&&request.publish&&!request.resume&&(!request.version||!request['notes-file']))throw Error('Supply --version and --notes-file for non-interactive publishing');
  const approvedCode=Number(request['confirm-android-code']);
  if(!request['dry-run']){
   if(!parseReleaseVersion(request['confirm-version'])||!Number.isSafeInteger(approvedCode)||approvedCode<1||approvedCode>2100000000){
    throw Error('Supply --confirm-version and --confirm-android-code');
   }
   if(!commitPattern.test(request['confirm-base']))throw Error('Supply --confirm-base with the approved full commit SHA');
   if(request.resume)confirmVersion({version:request.resume.slice(1),androidVersionCode:approvedCode},request);
   else confirmRelease({version:request.version??request['confirm-version'],androidVersionCode:approvedCode,base:readHead()},request);
  }
  await retryRead('GitHub access',()=>{gitEnvironment();return true;});
  const remote=await remoteRefs(), local=snapshotRefs(), base=readHead();
  let plan, directory;
  const versions=publishedVersions(remote,request.resume);
  if(request.resume){
   directory=join(staging,request.resume);
   plan=await readJSON(join(directory,'plan.json'));
   validateSavedPlan(plan,request.resume);
   if(!request['dry-run'])confirmRelease(plan,request);
   await releaseCommit(plan,false);
   if(plan.assets)await checkedArtifacts(directory,plan);
   const remoteTag=tagCommit(remote,plan.tag);
   if(![plan.base,plan.revision].includes(remote.get('refs/heads/main'))||remoteTag&&remoteTag!==plan.revision)throw Error('Remote refs differ from the saved plan');
  }else{
   if(!cleanWorktree()||remote.get('refs/heads/main')!==base)throw Error('Release requires clean main aligned with origin/main');
   execFileSync(process.execPath,['tool/app-version.mjs','--check'],{cwd:root,windowsHide:true});
   const selection=await selectVersion(request,prompt,versions);
   if(!selection)return;
   const {version,channel,previous}=selection;
   const tag='v'+version;
   const androidVersionCode=request['dry-run']&&request['confirm-android-code']===undefined
    ?Math.max(appVersion.androidVersionCode,...versions.map(item=>item.code))+1:approvedCode;
   if(!request['dry-run'])confirmRelease({version,androidVersionCode,base},request);
   checkCandidate(version,channel,androidVersionCode,versions);
   if(tagCommit(remote,tag)||tagCommit(local,tag)||await retryRead('GitHub release',()=>existingGitHubRelease(tag)))throw Error('Release tag already exists');
   const summary=(request.summary??(prompt&&!request['dry-run']?await prompt.question('Release summary: '):'')).trim();
   if(summary.length>120||/[\r\n\0]|抢先版/.test(summary))throw Error('Use a single current release summary of at most 120 characters');
   const notes=request['notes-file']?releaseNotes(await readFile(resolve(request['notes-file']),'utf8')):
    prompt&&!request['dry-run']?await editNotes(prompt,previous?'v'+previous:null,version):'';
   const title='Reeflat '+version+(summary?' · '+summary:'');
   plan={format:1,tag,version,channel,keep,androidVersionCode,base,revision:null,title,summary,notes,notesHash:digest(notes),phase:'planned'};
   directory=join(staging,tag);
   await releaseCommit(plan,false);
  }
  const signing=await releaseSigning();
  const configuration=await r2Credentials(signing.r2File);
  const previousChannel=await readR2Channel(configuration,plan.channel);
  if(!request.resume)plan.previousChannel=previousChannel;
  checkCandidate(plan.version,plan.channel,plan.androidVersionCode,versions,
   request.resume&&previousChannel?.version===plan.version?null:previousChannel);
  if(request.resume&&previousChannel?.version!==plan.version&&
    (previousChannel?.etag??null)!==(plan.previousChannel?.etag??null))throw Error('The R2 channel advanced after planning');
  console.log(JSON.stringify({tag:plan.tag,channel:plan.channel,androidVersionCode:plan.androidVersionCode,
   source:plan.revision??plan.base,title:plan.title,notesSha256:plan.notesHash,gitHub:repository,
   r2:'reeflat-releases/'+activeReleaseKey(plan.channel),keep:plan.keep,assets:Object.values(releaseAssetNames(plan.version)),phase:plan.phase},null,2));
  if(request['dry-run']){
   console.log('Dry run complete. Git, GitHub and R2 reads only.');
   return;
  }
  if(prompt&&(await prompt.question('Build, sign and publish this plan? [y/N] ')).trim().toLowerCase()!=='y')return;
  if(!plan.notes)throw Error('Release notes are required');
  await withReleaseLock(plan.tag,async()=>{
   const latest=await remoteRefs();
   if(latest.get('refs/heads/main')!==remote.get('refs/heads/main')||readHead()!==base)throw Error('Release baseline changed after confirmation');
   checkCandidate(plan.version,plan.channel,plan.androidVersionCode,publishedVersions(latest,request.resume));
   if(!request.resume){
    if(!cleanWorktree()||base!==plan.base)throw Error('Release baseline changed after confirmation');
    await mkdir(directory);
    await savePlan(directory,plan);
   }
   await execute(plan,directory,signing,configuration,request);
  });
 }finally{
  prompt?.close();
 }
}

if(process.argv[1]&&pathToFileURL(resolve(process.argv[1])).href===import.meta.url){
 main().catch(error=>{
  console.error('Release: '+(error.code==='EEXIST'?'A release lock or plan already exists. Verify its owner and use --resume for an existing plan.':error.message));
  process.exitCode=1;
 });
}
