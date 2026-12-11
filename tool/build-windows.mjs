import {execFile} from 'node:child_process';
import {createHash} from 'node:crypto';
import {copyFile,cp,readFile,readdir,realpath,stat,writeFile} from 'node:fs/promises';
import {isAbsolute,join,relative,sep} from 'node:path';
import {fileURLToPath} from 'node:url';
import {promisify} from 'node:util';
import {accountService} from './account-service.mjs';
import {appVersion,syncAppVersion} from './app-version.mjs';
import {buildDesktop} from './build-desktop.mjs';
import {buildOutput} from './build-output.mjs';

const exec=promisify(execFile);
const root=fileURLToPath(new URL('../',import.meta.url));
const digest=bytes=>createHash('sha256').update(bytes).digest('hex');

async function buildWindows(){
 const release=process.argv[2]==='--release';
 if(process.argv.length!==(release?3:2))throw Error('Use build:windows or build:windows -- --release');
 if(process.platform!=='win32')throw Error('Build Windows on Windows');
 const buildDirectory=process.env.REEFLAT_BUILD_DIR;
 if(buildDirectory&&!isAbsolute(buildDirectory))throw Error('REEFLAT_BUILD_DIR must be an absolute path');
 const lock=JSON.parse(await readFile(join(root,'tool/platform-toolchain.json'),'utf8'));
 if(process.versions.node!==lock.node)throw Error('Use Node '+lock.node);
 await syncAppVersion();
 const config=JSON.parse(await readFile(join(root,'apps/desktop/src-tauri/tauri.conf.json'),'utf8'));
 const desktop=JSON.parse(await readFile(join(root,'apps/desktop/package.json'),'utf8'));
 if(desktop.devDependencies['@tauri-apps/cli']!==lock.dependencies['@tauri-apps/cli']||
    config.identifier!=='app.reeflat.desktop.dev'||config.productName!=='Reeflat Dev'||config.version!==desktop.version)throw Error('Invalid desktop configuration');
 if(release)await requireUpdaterKey(config.plugins?.updater?.pubkey);
 const platform=release?'windows-release':'windows-dev', executable=release?'Reeflat.exe':'ReeflatDev.exe';
 const git=async (...args)=>(await exec('git',args,{cwd:root,windowsHide:true})).stdout.trim();
 const sourceCommit=await git('rev-parse','HEAD');
 const sourceDirty=!!await git('status','--porcelain');
 await buildOutput(platform,async (application,work)=>{
  const assets=await buildDesktop(join(buildDirectory||work,'tauri'),application,lock,release);
  const webAssets=await verifyWeb(assets.web,sourceCommit);
  const sidecar=await readFile(join(application,'reeflat-kernel.exe'));
  if(digest(sidecar)!==digest(await readFile(assets.sidecar))||!sidecar.includes(accountService)){
   throw Error('Invalid packaged sidecar or account source');
  }
  const sha256={
   [executable]:digest(await readFile(join(application,executable))),
   'reeflat-kernel.exe':digest(sidecar),
  };
  const notices=join(application,'licenses');
  await cp(join(assets.web,'licenses'),notices,{recursive:true});
  if(release){
   const setup='Reeflat_'+appVersion.version+'_x64-setup.exe';
   const portable='Reeflat_'+appVersion.version+'_x64-portable.zip';
   await exec('tar.exe',['-a','-cf',join(application,portable),'-C',application,executable,'reeflat-kernel.exe','licenses'],{windowsHide:true});
   for(const file of [setup,setup+'.sig'])await copyFile(join(assets.nsis,file),join(application,file));
   const signature=(await readFile(join(application,setup+'.sig'),'utf8')).trim();
   if(!Buffer.from(signature,'base64').toString('utf8').split('\n').some(line=>line.startsWith('trusted comment: ')&&line.split('\t').includes('version:'+appVersion.version)))
    throw Error('The NSIS signature must bind the application version');
   for(const file of [setup,setup+'.sig',portable])sha256[file]=digest(await readFile(join(application,file)));
   await writeFile(join(application,'SHA256SUMS.txt'),[setup,portable].map(file=>sha256[file]+'  '+file).join('\n')+'\n');
  }
  return {platform,identifier:release?'app.reeflat.desktop':config.identifier,version:appVersion.version,channel:appVersion.channel,executable,
   sourceCommit,sourceDirty,builtAt:new Date().toISOString(),status:'built',accountConfigured:true,
   accountOrigin:accountService,sha256,embedded:{icon:digest(await readFile(assets.icon)),web:webAssets}};
 });
 console.log('Windows build: build/'+platform+'/'+executable);
}

async function requireUpdaterKey(publicKey){
 const privateFile=process.env.TAURI_SIGNING_PRIVATE_KEY??'';
 if(!isAbsolute(privateFile)||!process.env.TAURI_SIGNING_PRIVATE_KEY_PASSWORD)
  throw Error('Set an external Minisign key path and TAURI_SIGNING_PRIVATE_KEY_PASSWORD');
 const insideRepo=relative(await realpath(root),await realpath(privateFile));
 if(!insideRepo.startsWith('..'+sep)&&!isAbsolute(insideRepo))throw Error('Store the Minisign private key outside the repository');
 if(!(await stat(privateFile)).isFile())throw Error('Missing Minisign private key file');
 if(typeof publicKey!=='string'||!/^[A-Za-z0-9+/]+={0,2}$/.test(publicKey)||!Buffer.from(publicKey,'base64').toString('utf8').startsWith('untrusted comment:'))
  throw Error('Missing committed Tauri Minisign public key');
}

async function verifyWeb(web,commit){
 const emojiDir=join(web,'_reeflat-emoji');
 const emojiManifest=JSON.parse(await readFile(join(emojiDir,'manifest.json'),'utf8'));
 if(emojiManifest.count!==Object.keys(emojiManifest.sha256).length||emojiManifest.count<2500)throw Error('Incomplete emoji resources');
 for(const [name,hash] of Object.entries(emojiManifest.sha256)){
  if(!/^[0-9a-f]{2}\/(?:[0-9a-f]{2,6}-)*[0-9a-f]{2,6}\.webp$/.test(name)||
     digest(await readFile(join(emojiDir,name)))!==hash)throw Error('Invalid emoji resource: '+name);
 }
 const buildInfo=JSON.parse(await readFile(join(web,'build-info.json'),'utf8'));
 if(buildInfo.commit!==commit.slice(0,12)||buildInfo.version!==appVersion.version||buildInfo.channel!==appVersion.channel)
  throw Error('Unexpected Web build identity');
 const entries=(await readdir(web,{recursive:true,withFileTypes:true})).filter(entry=>entry.isFile())
  .map(entry=>relative(web,join(entry.parentPath,entry.name)).split(sep).join('/')).sort();
 for(const name of ['index.html','build-info.json','_reeflat-emoji/manifest.json','api/docs/index.html',
  'api/docs/bootstrap.js','api/docs/swagger-ui.css','api/docs/swagger-ui-bundle.js','api/docs/THIRD_PARTY_NOTICES.txt']){
  if(!entries.includes(name)||(await stat(join(web,name))).size===0)throw Error('Missing embedded resource: '+name);
 }
 const inventory=[];
 for(const entry of entries)inventory.push([entry,digest(await readFile(join(web,entry)))]);
 return {sha256:digest(JSON.stringify(inventory)),files:entries.length,emoji:emojiManifest.count};
}

buildWindows().catch(error=>{
 console.error(error.stdout||'');
 console.error(error.stderr||error.message);
 process.exitCode=1;
});
