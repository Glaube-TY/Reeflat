import {selectUpdateKey,windowsTrust} from './release-trust.mjs';
import {spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {readFile,realpath,writeFile} from 'node:fs/promises';
import {dirname,isAbsolute,join,relative,sep} from 'node:path';
import {fileURLToPath} from 'node:url';
import {manifestMetadata} from './release-format.mjs';
import {appVersion} from './app-version.mjs';
import {releaseAssetNames} from './release-version.mjs';

const root=fileURLToPath(new URL('../',import.meta.url));
const {version,channel,androidVersionCode}=appVersion;
const prefix='https://github.com/Glaube-TY/Reeflat/releases/download/v'+version+'/';

async function createKey(path){
 if(!path||!isAbsolute(path))throw Error('Use an absolute path outside the repository');
 const parent=await realpath(dirname(path));
 const location=relative(await realpath(root),parent);
 if(!location.startsWith('..'+sep)&&location!=='..'&&!isAbsolute(location))throw Error('Store the private key outside the repository');
 const passwordFile=process.env.REEFLAT_MINISIGN_PASSWORD_FILE;
 if(passwordFile){
  const passwordPath=await realpath(passwordFile);
  if(dirname(passwordPath)!==parent)throw Error('Keep the password file beside its private key');
  const binding=join(root,'node_modules/@tauri-apps/cli/main.js');
  const generator=`
const [binding,key,passwordFile]=process.argv.slice(1);
const password=require('node:fs').readFileSync(passwordFile,'utf8').trim();
if(!password)process.exit(1);
require(binding).run(['signer','generate','--ci','--password',password,'--write-keys',key],'tauri').catch(()=>{process.exitCode=1;});
`;
  const result=spawnSync(process.execPath,['-e',generator,binding,path,passwordPath],{stdio:'ignore',windowsHide:true});
  if(result.status!==0)throw Error('Minisign key generation failed');
  return;
 }
 const cli=join(root,'node_modules/@tauri-apps/cli/tauri.js');
 const result=spawnSync(process.execPath,[cli,'signer','generate','--write-keys',path],{stdio:'inherit',windowsHide:true});
 if(result.status!==0)throw Error('Minisign key generation failed');
}

async function verifiedArtifact(directory,name,expected){
 const bytes=await readFile(join(directory,name));
 const sha256=createHash('sha256').update(bytes).digest('hex');
 if(!bytes.length||sha256!==expected)throw Error('Build manifest hash mismatch for '+name);
 if(bytes.length>256*1024*1024)throw Error('Release asset exceeds 256 MiB: '+name);
 return {sha256,size:bytes.length,bytes};
}

async function writeRelease(windows,android,destination,notesFile){
 if(!destination||!notesFile)throw Error('Use <windows-release> <android-release> <latest.json> <release-notes>');
 const [desktop,mobile]=await Promise.all([windows,android].map(async directory=>JSON.parse(await readFile(join(directory,'manifest.json'),'utf8'))));
 if(desktop.platform!=='windows-release'||desktop.identifier!=='app.reeflat.desktop'||mobile.platform!=='android-release'||mobile.release!==true||
    desktop.version!==version||mobile.version!==version||desktop.channel!==channel||mobile.channel!==channel||mobile.versionCode!==androidVersionCode||
    desktop.sourceDirty!==false||mobile.sourceDirty!==false||!/^[0-9a-f]{40}$/.test(desktop.sourceCommit)||desktop.sourceCommit!==mobile.sourceCommit)throw Error('Expected matching Windows and Android release builds');
 const {setup,portable,apk}=releaseAssetNames(version);
 const [signature,zip,androidPackage,installer]=await Promise.all([
  verifiedArtifact(windows,setup+'.sig',desktop.sha256[setup+'.sig']),
  verifiedArtifact(windows,portable,desktop.sha256[portable]),
  verifiedArtifact(android,'reeflat.apk',mobile.sha256['reeflat.apk']),
  verifiedArtifact(windows,setup,desktop.sha256[setup]),
 ]);
 const notes=(await readFile(notesFile,'utf8')).trim();
 if(Buffer.byteLength(notes)>16000)throw Error('Release notes exceed 16000 UTF-8 bytes');
 const installerSignature=signature.bytes.toString('utf8').trim();
 if(!installerSignature)throw Error('Missing Windows installer signature');
 const signingKey=selectUpdateKey(windowsTrust,process.env.REEFLAT_WINDOWS_SIGNING_KEY_ID);
 const manifest={version,notes,pub_date:new Date().toISOString(),
  platforms:{'windows-x86_64':{url:prefix+setup,signature:installerSignature,keyId:signingKey.keyId}},
  reeflat:{format:'reeflat-release',schema:1,requiredFeatures:['windows-key-id@1'],channel,commit:desktop.sourceCommit,sourceDirty:desktop.sourceDirty,androidVersionCode,
   windowsSetup:{url:prefix+setup,sha256:installer.sha256,size:installer.size},
   windowsPortable:{url:prefix+portable,sha256:zip.sha256,size:zip.size},
   android:{packageId:'app.reeflat.mobile',versionCode:androidVersionCode,abi:'arm64-v8a',minSdk:24,url:prefix+apk,sha256:androidPackage.sha256,size:androidPackage.size}}};
 const contents=JSON.stringify(manifest,null,2)+'\n';
 if(Buffer.byteLength(contents)>65536)throw Error('Release manifest exceeds 64 KiB');
 manifestMetadata(Buffer.from(contents),'Generated manifest',channel);
 const sums=[
  [setup,installer.sha256], [setup+'.sig',signature.sha256], [portable,zip.sha256], [apk,androidPackage.sha256],
  ['latest.json',createHash('sha256').update(contents).digest('hex')],
 ];
 await writeFile(destination,contents,{flag:'wx'});
 await writeFile(join(dirname(destination),'SHA256SUMS.txt'),sums.map(([name,digest])=>digest+'  '+name).join('\n')+'\n',{flag:'wx'});
 for(const [name,artifact] of [[setup,installer],[setup+'.sig',signature],[portable,zip],[apk,androidPackage]]){
  await writeFile(join(dirname(destination),name),artifact.bytes,{flag:'wx'});
 }
}

const args=process.argv.slice(2);
if(args[0]==='--key'&&args.length===2)await createKey(args[1]);
else if(args.length===4)await writeRelease(...args);
else throw Error('Use --key <path> or <windows-release> <android-release> <latest.json> <release-notes>');
