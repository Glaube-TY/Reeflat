import {parseReleaseVersion,releaseAssetNames} from './release-version.mjs';

export function activeReleaseKey(channel){
 if(channel!=='stable'&&channel!=='preview')throw Error('Invalid update channel');
 return 'updates/v1/'+channel+'/latest.json';
}

export function releaseDocument(bytes,label){
 if(bytes.length>65536)throw Error(label+': manifest exceeds 64 KiB');
 const text=new TextDecoder('utf-8',{fatal:true,ignoreBOM:true}).decode(bytes);
 const stack=[];
 for(const [token] of text.matchAll(/"(?:[^"\\]|\\.)*"\s*:?|[{}\[\]]/g)){
  if(token==='{'||token==='['){
   if(stack.length>=64)throw Error(label+': excessive nesting');
   stack.push(new Set());
  }else if(token==='}'||token===']')stack.pop();
  else if(token.endsWith(':')){
   const key=JSON.parse(token.slice(0,-1));
   const keys=stack.at(-1);
   if(!key.isWellFormed()||!keys||keys.has(key))throw Error(label+': invalid or duplicate JSON key');
   keys.add(key);
  }
 }
 return JSON.parse(text,(key,value,context)=>{
  if(typeof value==='string'&&!value.isWellFormed())throw Error(label+': invalid Unicode');
  if(typeof value==='number'&&(!Number.isFinite(value)||
     ['schema','size','versionCode','androidVersionCode','minSdk'].includes(key)&&
     (!Number.isSafeInteger(value)||!/^[-]?\d+$/.test(context.source))))throw Error(label+': invalid number');
  return value;
 });
}

const integer=(number,low,high)=>Number.isSafeInteger(number)&&number>=low&&number<=high;

// Security selectors are only valid at their documented locations. Other display metadata stays extensible.
export function checkReleaseFeatures(metadata){
 const product=metadata?.reeflat, windows=metadata?.platforms?.['windows-x86_64'];
 if(!product||!windows||Object.hasOwn(metadata,'requiredFeatures'))throw Error('Invalid feature envelope');
 const features=Object.hasOwn(product,'requiredFeatures')?product.requiredFeatures:[];
 if(!Array.isArray(features)||features.length>32||new Set(features).size!==features.length||
    !features.every(f=>f==='windows-key-id@1'))throw Error('Unsupported requiredFeatures: upgrade required');
 if(Object.keys(windows).some(k=>['publickey','algorithm','purpose','generation','signatures','signature','keyid'].includes(k.toLowerCase())&&k!=='signature'&&k!=='keyId')||
    (Object.hasOwn(windows,'keyId')!==features.includes('windows-key-id@1'))||
    (Object.hasOwn(windows,'keyId')&&(typeof windows.keyId!=='string'||!/^[A-Za-z0-9@+._:-]{1,128}$/.test(windows.keyId))))throw Error('Ambiguous or malformed installer signature');
}

export function manifestMetadata(bytes,label,requestedChannel){
 const metadata=releaseDocument(bytes,label);
 checkReleaseFeatures(metadata);
 const version=parseReleaseVersion(metadata?.version);
 const product=metadata?.reeflat;
 if(!version||product?.format!=='reeflat-release'||product.schema!==1||product.channel!==version.channel||
    requestedChannel!==undefined&&requestedChannel!==product.channel||
    typeof product.commit!=='string'||!/^[a-f0-9]{40}$/.test(product.commit)||
    Object.hasOwn(product,'sourceDirty')&&typeof product.sourceDirty!=='boolean'||
    Object.hasOwn(metadata,'notes')&&(typeof metadata.notes!=='string'||Buffer.byteLength(metadata.notes)>16000)||
    Object.hasOwn(metadata,'pub_date')&&(typeof metadata.pub_date!=='string'||
     !/^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?(?:Z|[+-]\d\d:\d\d)$/.test(metadata.pub_date)||!Number.isFinite(Date.parse(metadata.pub_date)))){
  throw Error(label+': invalid Reeflat release manifest');
 }
 const names=releaseAssetNames(metadata.version);
 const prefix='https://github.com/Glaube-TY/Reeflat/releases/download/v'+metadata.version+'/';
 const windows=metadata.platforms?.['windows-x86_64'];
 const android=product.android;
 for(const [asset,name] of [[product.windowsSetup,names.setup],[product.windowsPortable,names.portable],[android,names.apk]]){
  if(asset?.url!==prefix+name||!integer(asset.size,1,256*1024*1024)||typeof asset.sha256!=='string'||!/^[a-f0-9]{64}$/.test(asset.sha256)){
   throw Error(name+': invalid manifest metadata');
  }
 }
 if(windows?.url!==prefix+names.setup||typeof windows.signature!=='string'||!windows.signature.trim()||
    android.packageId!=='app.reeflat.mobile'||android.abi!=='arm64-v8a'||!integer(android.minSdk,24,2147483647)||
    !integer(android.versionCode,1,2100000000)||Object.hasOwn(product,'androidVersionCode')&&product.androidVersionCode!==android.versionCode){
  throw Error(label+': invalid platform metadata');
 }
 return metadata;
}
