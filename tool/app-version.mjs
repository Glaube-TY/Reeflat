import {readFile,writeFile} from 'node:fs/promises';
import {resolve} from 'node:path';
import {pathToFileURL} from 'node:url';
import {parseArgs} from 'node:util';
import appVersion from './app-version.json' with {type:'json'};
import {bundledPlugins,bundledAppearances} from './builtin-extensions.mjs';
import {parseReleaseVersion} from './release-version.mjs';

const {version,androidVersionCode,channel}=appVersion;
if(parseReleaseVersion(version)?.channel!==channel||
 !Number.isSafeInteger(androidVersionCode)||androidVersionCode<1||androidVersionCode>2100000000)throw Error('Invalid tool/app-version.json');

const buildInfoPackage='github.com/Glaube-TY/Reeflat/kernel/internal/buildinfo';
export const goVersionFlags='-X '+buildInfoPackage+'.Version='+version+' -X '+buildInfoPackage+'.Channel='+channel;
export {appVersion};

const packageVersion=/^(\s*"version": ")[^"]+(")/m;
const minimumVersion=/^(\s*"minAppVersion": ")[^"]+(")/m;
const compiledMinimum=/(\\"minAppVersion\\":\\")[^"\\]+(\\")/g;
export const examplePlugins=['text-pipeline','text-tools'];
const projections=[
 ...examplePlugins.map(key=>['examples/plugins/'+key+'/plugin.json',[[minimumVersion,'version']]]),
 ...Object.keys(bundledPlugins).map(key=>['plugins/'+key+'/plugin.json',[[minimumVersion,'version']]]),
 ...bundledAppearances.map(({directory})=>['themes/'+directory+'/plugin.json',[[minimumVersion,'version']]]),
 ['kernel/builtin/registry_gen.go',[[compiledMinimum,'version',Object.keys(bundledPlugins).length+bundledAppearances.length]]],
 ['kernel/contract/extension_version.go',[[/^(const developmentAppVersion = ")[^"]+(")/m,'version']]],
 ['sdk/theme/pack.mjs',[[/^(const defaultMinimum = ")[^"]+(")/m,'version']]],
 ['apps/desktop/src-tauri/tauri.conf.json',[[packageVersion,'version']]],
 ['apps/desktop/package.json',[[packageVersion,'version']]],
 ['apps/web/package.json',[[packageVersion,'version']]],
 ['apps/desktop/src-tauri/Cargo.toml',[[/^(version = ")[^"]+(")/m,'version']]],
 ['apps/desktop/src-tauri/Cargo.lock',[[/(\[\[package\]\]\r?\nname = "reeflat-tauri"\r?\nversion = ")[^"]+(")/,'version']]],
 ['package-lock.json',[
  [/("apps\/desktop": \{\r?\n\s*"name": "@reeflat\/desktop",\r?\n\s*"version": ")[^"]+(")/,'version'],
  [/("apps\/web": \{\r?\n\s*"name": "@reeflat\/web",\r?\n\s*"version": ")[^"]+(")/,'version']
 ]],
 ['apps/android/app/build.gradle',[
  [/^(\s*versionCode )[0-9]+(\r?$)/m,'androidVersionCode'],
  [/^(\s*versionName ")[^"]+(")/m,'version']
 ]]
];

export const appVersionFiles=['tool/app-version.json',...projections.map(([name])=>name)];

export function projectAppVersion(name,original,release,changes){
 if(name==='tool/app-version.json'){
  const newline=original.includes('\r\n')?'\r\n':'\n';
  const {version,androidVersionCode,channel}=release;
  const current=JSON.parse(original);
  for(const field of ['version','androidVersionCode','channel'])changes?.push({name,field,from:current[field],to:release[field]});
  return JSON.stringify({version,androidVersionCode,channel},null,2).replaceAll('\n',newline)+newline;
 }
 const fields=projections.find(([path])=>path===name)?.[1];
 if(!fields)throw Error('Unknown version projection: '+name);
 let projected=original;
 for(const [pattern,field,count=1] of fields){
  let matched=0;
  projected=projected.replace(pattern,(match,prefix,suffix)=>{
   matched++;
   changes?.push({name,field,from:match.slice(prefix.length,match.length-suffix.length),to:release[field]});
   return prefix+release[field]+suffix;
  });
  if(matched!==count)throw Error('Unexpected application version field count in '+name);
 }
 return projected;
}

export function confirmVersion(release,approval){
 if(approval?.['confirm-version']!==release.version||approval?.['confirm-android-code']!==String(release.androidVersionCode)){
  throw Error('Supply exact --confirm-version and --confirm-android-code values before writing');
 }
}

export function showProjections(changes){
 for(const {name,field,from,to} of changes)console.log(name+' '+field+': '+from+' -> '+to);
}

export async function syncAppVersion(write=false,approval){
 if(write)confirmVersion(appVersion,approval);
 const changes=[],mismatches=[];
 for(const [name] of projections){
  const file=new URL('../'+name,import.meta.url);
  const original=await readFile(file,'utf8');
  const projected=projectAppVersion(name,original,appVersion,changes);
  if(original===projected)continue;
  mismatches.push({file,name,original,projected});
 }
 if(!write){
  if(mismatches.length)throw Error('Version projection mismatch: '+mismatches.map(item=>item.name).join(', '));
  return;
 }
 showProjections(changes);
 confirmVersion(JSON.parse(await readFile(new URL('./app-version.json',import.meta.url),'utf8')),approval);
 for(const {file,name,original} of mismatches){
  if(await readFile(file,'utf8')!==original)throw Error('Version projection changed: '+name);
 }
 for(const {file,projected} of mismatches)await writeFile(file,projected,'utf8');
}

if(process.argv[1]&&pathToFileURL(resolve(process.argv[1])).href===import.meta.url){
 const mode=process.argv[2];
 if(mode!=='--write'&&(process.argv.length!==3||!['--check','--go-ldflags'].includes(mode)))throw Error('Use --check, --write or --go-ldflags');
 const {values}=parseArgs({args:process.argv.slice(3),options:{'confirm-version':{type:'string'},'confirm-android-code':{type:'string'}}});
 await syncAppVersion(mode==='--write',values);
 if(mode==='--go-ldflags')process.stdout.write(goVersionFlags);
}
