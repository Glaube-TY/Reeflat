import {readFile,writeFile} from 'node:fs/promises';
import {resolve} from 'node:path';
import {pathToFileURL} from 'node:url';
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

export function projectAppVersion(name,original,release){
 if(name==='tool/app-version.json'){
  const newline=original.includes('\r\n')?'\r\n':'\n';
  const {version,androidVersionCode,channel}=release;
  return JSON.stringify({version,androidVersionCode,channel},null,2).replaceAll('\n',newline)+newline;
 }
 const fields=projections.find(([path])=>path===name)?.[1];
 if(!fields)throw Error('Unknown version projection: '+name);
 let projected=original;
 for(const [pattern,field,count=1] of fields){
  let matched=0;
  projected=projected.replace(pattern,(_,prefix,suffix)=>{
   matched++;
   return prefix+release[field]+suffix;
  });
  if(matched!==count)throw Error('Unexpected application version field count in '+name);
 }
 return projected;
}

export async function syncAppVersion(write=false){
 const mismatches=[];
 for(const [name] of projections){
  const file=new URL('../'+name,import.meta.url);
  const original=await readFile(file,'utf8');
  const projected=projectAppVersion(name,original,appVersion);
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
