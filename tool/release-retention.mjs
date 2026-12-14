import {createHash} from 'node:crypto';
import {listR2ReleaseObjects,liveRelease,releaseObjectVersion,removeR2ReleaseObject,retentionFeeds,verifyR2Archive} from './release-r2.mjs';
import {releaseJournal} from './release-transaction.mjs';
import {compareReleaseVersions,parseReleaseVersion,releaseAssetNames} from './release-version.mjs';

export function retentionCount(value='2'){
 if(!/^[1-9]\d*$/.test(value)||!Number.isSafeInteger(Number(value)))throw Error('Use --keep with a positive integer');
 return Number(value);
}

const bridgeVersions=[];

export function retentionPlan(objects,feeds,channel,keep=2,protectedVersions=[]){
 if(!['stable','preview'].includes(channel)||!feeds[channel])throw Error('No live R2 channel to protect');
 if(!Array.isArray(protectedVersions))throw Error('Expected a list of protected releases');
 const protectedSet=new Set();
 for(const version of [...bridgeVersions,...protectedVersions]){
  const parsed=parseReleaseVersion(version);
  if(!parsed)throw Error('Invalid protected release version');
  if(parsed.channel===channel)protectedSet.add(version);
 }
 const groups=new Map();
 for(const object of objects){
  const version=releaseObjectVersion(object.key);
  if(parseReleaseVersion(version)?.channel!==channel)continue;
  if(!groups.has(version))groups.set(version,[]);
  groups.get(version).push(object);
 }
 const versions=[...groups.keys()].sort((a,b)=>compareReleaseVersions(b,a));
 const newest=versions.slice(0,retentionCount(keep));
 const retained=versions.filter(version=>newest.includes(version)||liveRelease(feeds,version)||protectedSet.has(version));
 const obsolete=versions.filter(version=>!retained.includes(version));
 if(obsolete.length){
  for(const version of new Set([...newest,feeds[channel].version,...protectedSet])){
   const keys=new Set(groups.get(version)?.map(object=>object.key));
   if(Object.values(releaseAssetNames(version)).some(name=>!keys.has('releases/v'+version+'/'+name))){
    throw Error('Incomplete retained R2 release: v'+version);
   }
  }
 }
 const candidates=obsolete.flatMap(version=>groups.get(version));
 const plannedBytes=candidates.reduce((sum,object)=>sum+object.size,0);
 const protectedReleases=[...protectedSet].sort(compareReleaseVersions);
 const fingerprint=createHash('sha256').update(JSON.stringify({channel,keep,feeds,objects,obsolete,protectedReleases})).digest('hex');
 return {channel,keep,feeds,protectedReleases,retained,obsolete,candidates,plannedBytes,fingerprint};
}

export async function inspectRetention(configuration,channel,keep){
 const feeds=await retentionFeeds(configuration);
 const objects=await listR2ReleaseObjects(configuration);
 return retentionPlan(objects,feeds,channel,keep,configuration.protectedVersions);
}

export async function pruneR2(plan,configuration,save,{approval,published}){
 if(plan.retention?.completedAt)return;
 if(plan.retention)throw Error('Interrupted R2 cleanup. Reconcile the journal and run --prune-r2 --dry-run');
 const result=await inspectRetention(configuration,plan.channel,plan.keep);
 const {channel,feeds,retained,obsolete,candidates,plannedBytes,fingerprint}=result;
 if(published){
  if(plan.phase!=='verified'||published.version!==plan.version||feeds[channel].version!==plan.version||
     feeds[channel].sha256!==published.active.sha256)throw Error('Release is not verified on the live channel');
 }else if(approval!==fingerprint){
  throw Error('R2 inventory differs from the dry run. Run --prune-r2 --dry-run again');
 }
 const journal=releaseJournal(plan,save);
 plan.retention={...result,deleted:0,freedBytes:0};
 await save();
 console.log(JSON.stringify({retained,obsolete,plannedBytes,keys:candidates.map(item=>item.key)},null,2));
 for(const version of obsolete){
  await verifyR2Archive(configuration,version,candidates.filter(item=>releaseObjectVersion(item.key)===version));
 }
 for(const object of candidates){
  await removeR2ReleaseObject(configuration,channel,feeds,object,journal);
  plan.retention.deleted++;
  plan.retention.freedBytes+=object.size;
  await save();
 }
 plan.retention.completedAt=new Date().toISOString();
 await save();
}
