import {createHash,createPublicKey,generateKeyPairSync,sign,verify} from "node:crypto";
import {createReadStream,readFileSync,writeFileSync} from "node:fs";
import {basename,join} from "node:path";
import {pathToFileURL} from "node:url";
import {execFileSync} from "node:child_process";

function requireValue(valid){
 if(!valid)throw Error("Invalid release input");
}
export function canonical(value){
 if(Array.isArray(value))return "["+value.map(canonical).join(",")+"]";
 if(value!==null&&typeof value==="object")return "{"+Object.keys(value).sort().map(key=>JSON.stringify(key)+":"+canonical(value[key])).join(",")+"}";
 requireValue(value===null||["boolean","string"].includes(typeof value)||Number.isSafeInteger(value));
 return JSON.stringify(value);
}
function save(path,bytes){
 writeFileSync(path,bytes,{mode:0o600,flag:"wx"});
}
function read(path){
 const raw=readFileSync(path);
 requireValue(raw.length<=65536);
 const value=JSON.parse(raw);
 requireValue(raw.equals(Buffer.from(canonical(value))));
 return value;
}
function keyText(key){
 const publicKey=createPublicKey(key).export({format:"jwk"});
 requireValue(publicKey.crv==="Ed25519");
 return Buffer.from(publicKey.x,"base64url").toString("base64");
}
export function generate(path){
 const pair=generateKeyPairSync("ed25519");
 save(path,pair.privateKey.export({format:"pem",type:"pkcs8"}));
 save(path+".pub",keyText(pair.privateKey));
}
function message(domain,body){
 return Buffer.from("reeflat-release-"+domain+"\n"+canonical(body));
}
function seal(domain,body,key){
 return {...body,signature:sign(null,message(domain,body),key).toString("base64")};
}
function authenticate(domain,{signature,...body},key){
 const raw=Buffer.from(key,"base64");
 requireValue(raw.length===32&&raw.toString("base64")===key);
 const publicKey=createPublicKey({format:"jwk",key:{kty:"OKP",crv:"Ed25519",x:raw.toString("base64url")}});
 const proof=Buffer.from(signature,"base64");
 requireValue(proof.toString("base64")===signature&&verify(null,message(domain,body),publicKey,proof));
}
function positive(number){
 return Number.isSafeInteger(number)&&number>0;
}
export function delegate(root,publicKey,keyId,generation,validFrom,validUntil){
 requireValue(keyText(root)!==publicKey&&/^[a-zA-Z0-9-]{1,96}$/.test(keyId)&&positive(generation)&&positive(validFrom)&&validUntil>validFrom);
 return seal("root",{generation,keyId,publicKey,revoked:false,validFrom,validUntil},root);
}
const versionPattern=/^(?:0|[1-9]\d{0,8})\.(?:0|[1-9]\d{0,8})\.(?:0|[1-9]\d{0,8})(?:-rc\.[1-9]\d{0,8})?$/;
const digestPattern=/^[a-f0-9]{64}$/;
function fields(value,names){
 requireValue(canonical(Object.keys(value).sort())===canonical(names.split(" ").sort()));
}
export function verifyEnvelope(doc,root,now=Date.now()){
 requireValue(Buffer.byteLength(canonical(doc))<=65536);
 const {delegation,channel,sequence,version,publishedAt,expiresAt,assets}=doc;
 fields(doc,"assets channel commit delegation expiresAt keyId notes publishedAt requiredFeatures sequence series signature sourceDirty version");
 fields(delegation,"generation keyId publicKey revoked signature validFrom validUntil");
 requireValue(typeof doc.keyId==="string"&&/^[a-zA-Z0-9-]{1,96}$/.test(doc.keyId)&&typeof doc.commit==="string");
 authenticate("root",delegation,root);
 requireValue(delegation.publicKey!==root&&positive(delegation.generation)&&delegation.revoked===false&&delegation.keyId===doc.keyId);
 authenticate("manifest",doc,delegation.publicKey);
 requireValue(doc.series==="reeflat"&&doc.sourceDirty===false&&/^[a-f0-9]{40}$/.test(doc.commit)&&canonical(doc.requiredFeatures)==="[]");
 requireValue(positive(sequence)&&versionPattern.test(version)&&channel===(version.includes("-")?"preview":"stable"));
 requireValue(positive(publishedAt)&&positive(expiresAt)&&positive(delegation.validUntil)&&positive(delegation.validFrom)&&delegation.validFrom<=publishedAt&&publishedAt<=now&&now<expiresAt&&expiresAt<=delegation.validUntil);
 requireValue(typeof doc.notes==="string"&&Buffer.byteLength(doc.notes)<=16384);
 const names=filenames(version);
 for(const kind of Object.keys(assets)){
  const item=assets[kind];
  fields(item,kind==="docker"?"sha256":kind==="android"?"abi filename minSdk packageId sha256 size versionCode":"filename sha256 size");
  requireValue(typeof item.sha256==="string"&&digestPattern.test(item.sha256));
  if(kind==="docker")continue;
  requireValue(Object.hasOwn(names,kind)&&names[kind]===item.filename&&positive(item.size)&&item.size<=268435456);
  if(kind==="android")requireValue(item.packageId==="app.reeflat.mobile"&&item.minSdk===26&&item.abi==="arm64-v8a"&&positive(item.versionCode)&&item.versionCode<=2100000000);
 }
 requireValue(Object.keys(assets).length>0);
 return doc;
}
function filenames(version){
 const prefix="Reeflat_"+version+"_";
 return {windowsSetup:prefix+"x64-setup.exe",windowsPortable:prefix+"x64-portable.zip",android:prefix+"arm64-v8a.apk"};
}
async function measure(path){
 const hash=createHash("sha256");
 let size=0;
 for await(const chunk of createReadStream(path)){
  size+=chunk.length;
  requireValue(size<=268435456);
  hash.update(chunk);
 }
 return {filename:basename(path),size,sha256:hash.digest("hex")};
}
export async function issue(directory,settings,delegation,key,root){
 const {version,commit,sequence,notes,expiresAt,versionCode}=settings;
 requireValue(settings.sourceDirty===false&&versionPattern.test(version)&&keyText(key)===delegation.publicKey);
 const assets={};
 for(const [kind,filename] of Object.entries(filenames(version)))assets[kind]=await measure(join(directory,filename));
 Object.assign(assets.android,{versionCode,packageId:"app.reeflat.mobile",minSdk:26,abi:"arm64-v8a"});
 if(settings.docker)assets.docker=settings.docker;
 const doc=seal("manifest",{series:"reeflat",channel:version.includes("-")?"preview":"stable",version,commit,sequence,publishedAt:Date.now(),expiresAt,notes,requiredFeatures:[],sourceDirty:false,assets,delegation,keyId:delegation.keyId},key);
 return verifyEnvelope(doc,root);
}
function strong(etag){
 requireValue(typeof etag==="string"&&/^"[-a-zA-Z0-9_.]+"$/.test(etag));
 return etag;
}
function objects(doc){
 return Object.values(doc.assets).filter(item=>item.filename).map(item=>"releases/"+doc.version+"/"+item.sha256+"/"+item.filename);
}
export function plan({bucket,heads,objects:inventory,history},candidate,root){
 requireValue(bucket==="reeflat-releases");
 verifyEnvelope(candidate,root);
 const channel=candidate.channel;
 const retain=new Set(objects(candidate));
 const removed=new Set();
 for(const lane of ["stable","preview"]){
  const prior=history[lane];
  requireValue(Array.isArray(prior)&&Object.hasOwn(heads,lane));
  let ceiling=lane===channel?candidate.sequence:Infinity;
  let retained=Number(lane===channel);
  const versions=new Set(lane===channel?[candidate.version]:[]);
  for(const doc of prior){
   verifyEnvelope(doc,root,doc.publishedAt);
   requireValue(doc.sequence<ceiling&&doc.channel===lane);
   ceiling=doc.sequence;
   if(lane===channel){
    requireValue(doc.delegation.generation<candidate.delegation.generation||canonical(doc.delegation)===canonical(candidate.delegation));
    if(doc.version===candidate.version)requireValue(canonical(doc.assets)===canonical(candidate.assets));
    else if(doc.assets.android)requireValue(doc.assets.android.versionCode<candidate.assets.android.versionCode);
   }
   if(versions.has(doc.version))continue;
   versions.add(doc.version);
   for(const path of objects(doc))(retained<2?retain:removed).add(path);
   retained++;
  }
  if(prior.length) {
   requireValue(heads[lane]?.sha256===createHash("sha256").update(canonical(prior[0])).digest("hex"));
   strong(heads[lane].etag);
  } else requireValue(heads[lane]===null);
 }
 const uploads=objects(candidate).map(path=>({path,ifNoneMatch:"*"}));
 const head={path:"updates/"+channel+"/latest.json",...(heads[channel]?{ifMatch:strong(heads[channel].etag)}:{ifNoneMatch:"*"})};
 const cleanup=[...removed].filter(path=>!retain.has(path)&&Object.hasOwn(inventory,path)).map(path=>({path,ifMatch:strong(inventory[path])}));
 return {bucket,dryRun:true,uploads,head,cleanup};
}
async function main([action,...args]){
 const [first,second,third,fourth,fifth,sixth]=args;
 const publicText=path=>readFileSync(path,"utf8").trim();
 switch(action){
  case "generate": return generate(first);
  case "delegate":return save(sixth,canonical(delegate(readFileSync(first),publicText(second),third,Number(fourth),Date.now(),Number(fifth))));
  case "sign":{
   const settings=JSON.parse(readFileSync(second));
   const git=(...args)=>execFileSync("git",args,{encoding:"utf8"}).trim();
   requireValue(git("status","--porcelain")===""&&git("rev-parse","HEAD")===settings.commit);
   const doc=await issue(first,settings,read(third),readFileSync(fourth),publicText(fifth));
   return save(join(first,"latest.json"),canonical(doc));
  }
  case "verify":{
   const doc=verifyEnvelope(read(join(first,"latest.json")),publicText(second));
   for(const item of Object.values(doc.assets)){
    if(!item.filename)continue;
    const measured=await measure(join(first,item.filename));
    requireValue(measured.size===item.size&&measured.sha256===item.sha256);
   }
   console.log(doc.version,doc.channel,doc.sequence,"verified");
   return;
  }
  case "--plan":return console.log(canonical(plan(JSON.parse(readFileSync(first)),read(second),publicText(third))));
  default:throw Error("Expected generate, delegate, sign, verify or --plan");
 }
}
if(process.argv[1]&&import.meta.url===pathToFileURL(process.argv[1]).href){
 main(process.argv.slice(2)).catch(()=>{console.error("Release operation refused");process.exitCode=1;});
}
