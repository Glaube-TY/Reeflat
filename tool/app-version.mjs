import {readFile,writeFile} from 'node:fs/promises';
import {resolve} from 'node:path';
import {pathToFileURL} from 'node:url';
import appVersion from './app-version.json' with {type:'json'};

const {version,androidVersionCode,channel}=appVersion;
if(!/^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$/.test(version)||
 !Number.isSafeInteger(androidVersionCode)||androidVersionCode<1||androidVersionCode>2100000000||
 !/^[a-z][a-z0-9-]{0,31}$/.test(channel))throw Error('Invalid tool/app-version.json');

const buildInfoPackage='github.com/Glaube-TY/Reeflat/kernel/internal/buildinfo';
export const goVersionFlags='-X '+buildInfoPackage+'.Version='+version+' -X '+buildInfoPackage+'.Channel='+channel;
export {appVersion};

const packageVersion=/^(\s*"version": ")[^"]+(")/m;
const projections=[
 ['apps/desktop/src-tauri/tauri.conf.json',[[packageVersion,version]]],
 ['apps/desktop/package.json',[[packageVersion,version]]],
 ['apps/web/package.json',[[packageVersion,version]]],
 ['apps/desktop/src-tauri/Cargo.toml',[[/^(version = ")[^"]+(")/m,version]]],
 ['apps/desktop/src-tauri/Cargo.lock',[[/(\[\[package\]\]\r?\nname = "reeflat-tauri"\r?\nversion = ")[^"]+(")/,version]]],
 ['package-lock.json',[
  [/("apps\/desktop": \{\r?\n\s*"name": "@reeflat\/desktop",\r?\n\s*"version": ")[^"]+(")/,version],
  [/("apps\/web": \{\r?\n\s*"name": "@reeflat\/web",\r?\n\s*"version": ")[^"]+(")/,version]
 ]],
 ['apps/android/app/build.gradle',[
  [/^(\s*versionCode )[0-9]+(\r?$)/m,androidVersionCode],
  [/^(\s*versionName ")[^"]+(")/m,version]
 ]]
];

export async function syncAppVersion(write=false){
 const mismatches=[];
 for(const [name,fields] of projections){
  const file=new URL('../'+name,import.meta.url);
  const original=await readFile(file,'utf8');
  let projected=original;
  for(const [pattern,value] of fields){
   if(!pattern.test(projected))throw Error('Missing application version in '+name);
   projected=projected.replace(pattern,(_,prefix,suffix)=>prefix+value+suffix);
  }
  if(original===projected)continue;
  if(write)await writeFile(file,projected,'utf8');
  else mismatches.push(name);
 }
 if(mismatches.length)throw Error('Run node tool/app-version.mjs --write for: '+mismatches.join(', '));
}

if(process.argv[1]&&pathToFileURL(resolve(process.argv[1])).href===import.meta.url){
 const mode=process.argv[2];
 if(process.argv.length!==3||!['--check','--write','--go-ldflags'].includes(mode))throw Error('Use --check, --write or --go-ldflags');
 await syncAppVersion(mode==='--write');
 if(mode==='--go-ldflags')process.stdout.write(goVersionFlags);
}
