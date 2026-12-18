#!/usr/bin/env node
import {createHash} from 'node:crypto';
import {lstat,mkdir,readFile,writeFile} from 'node:fs/promises';
import path from 'node:path';
import {pathToFileURL} from 'node:url';
import {packageZip} from './zip.mjs';

const versionPattern = /^(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})(?:-rc\.([1-9][0-9]{0,8}))?$/;
const defaultMinimum = "0.0.4";

export async function init(directory,kind='theme') {
 const root=path.resolve(directory),key=path.basename(root);
 if(!/^[a-z][a-z0-9]*([._-][a-z0-9]+)*$/.test(key)||key.length>64||key==='reeflat-default'||!['theme','icons'].includes(kind))throw Error('Invalid extension identity');
 const icons=kind==='icons';
 const manifest={format:1,minAppVersion:defaultMinimum,key,version:'1.0.0',name:{en:key,zh:key},runtime:'static',entry:null,maxInstances:null,operations:[],providedApis:[],apiDependencies:[],defaultViewKey:null,views:[],configuration:[],intervals:[],storage:null,dependencies:[],appearance:{entry:icons?null:'theme.css',resources:[icons?'reeflat-settings.svg':'theme.css'],icons:icons?{'reeflat-settings':'reeflat-settings.svg'}:{}}};
 await mkdir(root);
 await writeFile(path.join(root,'plugin.json'),JSON.stringify(manifest,null,2)+'\n',{flag:'wx'});
 await writeFile(path.join(root,icons?'reeflat-settings.svg':'theme.css'),icons?'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"><path d="M4 7h9m4 0h3M4 17h3m4 0h9"/><circle cx="15" cy="7" r="2"/><circle cx="9" cy="17" r="2"/></svg>':':root { --rf-accent: #39745a; }\n',{flag:'wx'});
}

async function appearanceSource(directory) {
 const root=path.resolve(directory);
 let total=0;
 async function read(name) {
  if(!/^[a-z0-9._/-]+$/.test(name)||name.startsWith('/')||name.includes('..')||name.includes('//')||name.endsWith('/'))throw Error('Unsafe asset path');
  let current=root;
  const directory=await lstat(root);
  if(!directory.isDirectory()||directory.isSymbolicLink())throw Error('Source must be a regular directory');
  for(const [index,part]of name.split('/').entries()) {
   current=path.join(current,part);const stat=await lstat(current);
   if(stat.isSymbolicLink()||(index===name.split('/').length-1?!stat.isFile():!stat.isDirectory()))throw Error('Links and special files are not extension assets');
   if(stat.isFile()&&stat.size>1024*1024)throw Error('Asset size limit');
  }
  const bytes=await readFile(current);total+=bytes.length;
  if(bytes.length>1024*1024||total>4*1024*1024)throw Error('Package size limit');
  return bytes;
 }
 const manifest=JSON.parse(new TextDecoder('utf-8',{fatal:true}).decode(await read('plugin.json'))),appearance=manifest.appearance;
 if(manifest.format!==1||Object.hasOwn(manifest,'sdk')||Object.hasOwn(manifest,'dataSchemaVersion'))throw Error('Expected a format 1 static extension without sdk or dataSchemaVersion');
 if(!Array.isArray(manifest.views)||manifest.views.length||manifest.defaultViewKey!==null||Object.hasOwn(manifest,'searchSources'))throw Error('Static extensions cannot declare views or search sources');
 if(Object.hasOwn(manifest,'appIcon')||['operations','providedApis','apiDependencies','dependencies','configuration','intervals'].some(key=>Object.hasOwn(manifest,key)&&(!Array.isArray(manifest[key])||manifest[key].length)))throw Error('Static extensions cannot declare executable operations');
 if(typeof manifest.minAppVersion!=='string'||versionPattern.exec(manifest.minAppVersion)?.[0]!==manifest.minAppVersion)throw Error('Expected minAppVersion in x.y.z or x.y.z-rc.N format');
 const fields=['format','minAppVersion','key','version','name','description','runtime','entry','maxInstances','operations','providedApis','apiDependencies','defaultViewKey','views','configuration','intervals','storage','dependencies','appearance','environments','files','collections'];
 for(const key of Object.keys(manifest))if(!fields.includes(key))throw Error('plugin.json: unexpected field '+key);
 const limit=256;
 if(manifest.runtime!=='static'||manifest.entry!==null||!appearance||!Array.isArray(appearance.resources)||!appearance.resources.length||appearance.resources.length>limit||!appearance.icons||typeof appearance.icons!=='object'||Array.isArray(appearance.icons))throw Error('Expected an inert extension manifest');
 const kind=typeof appearance.entry==='string'&&appearance.entry.endsWith('.css')?'theme':appearance.entry===null?'icons':undefined;
 if(!kind||Object.keys(appearance.icons).length>limit||kind==='theme'&&Object.keys(appearance.icons).length||kind==='icons'&&!Object.keys(appearance.icons).length)throw Error('Themes and icon packs must be separate packages');
 if(kind==='theme'&&!appearance.resources.includes(appearance.entry)||Object.values(appearance.icons).some(name=>!appearance.resources.includes(name)||!/[.](svg|png|jpe?g|webp)$/.test(name)))throw Error('Missing extension entry');
 const files={},metadata={};
 for(const name of appearance.resources) {
  if(Object.hasOwn(files,name)||!/[.](css|svg|png|jpe?g|webp|woff2)$/.test(name)||kind==='icons'&&!/[.](svg|png|jpe?g|webp)$/.test(name))throw Error('Invalid inert resource');
  const bytes=await read(name);files[name]=bytes;metadata[name]={size:bytes.length,sha256:createHash('sha256').update(bytes).digest('hex')};
 }
 return {manifest:{...manifest,files:metadata},files};
}

export async function appearanceEnvelope(directory) {
 const {manifest,files}=await appearanceSource(directory);
 return {manifest,files:Object.fromEntries(Object.entries(files).map(([name,bytes])=>[name,bytes.toString('base64')]))};
}

export async function pack(directory,output) {
 const root=path.resolve(directory),target=path.resolve(output),relative=path.relative(root,target);
 if(!relative.startsWith('..'+path.sep)&&!path.isAbsolute(relative))throw Error('Package output must be outside the source directory');
 if(!target.toLowerCase().endsWith('.zip'))throw Error('Expected a .zip output');
 const {manifest,files}=await appearanceSource(root);
 const bytes=packageZip(manifest,files);
 await writeFile(target,bytes,{flag:'wx'});
}

if(process.argv[1]&&import.meta.url===pathToFileURL(process.argv[1]).href) {
 const [command,source,output]=process.argv.slice(2);
 if(command==='init'&&source&&(!output||output==='icons')&&process.argv.length<=5)await init(source,output??'theme');
 else if(command==='build'&&source&&output&&process.argv.length===5)await pack(source,output);
 else throw Error('Usage: reeftheme init <directory> [icons] | reeftheme build <directory> <package.zip>');
}
