#!/usr/bin/env node
import {createHash} from 'node:crypto';
import {lstat,mkdir,readFile,writeFile} from 'node:fs/promises';
import path from 'node:path';
import {pathToFileURL} from 'node:url';
import {displayPaths,checkDisplay} from './display.mjs';
import {packageZip} from './zip.mjs';

const versionPattern = /^(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})(?:-rc\.([1-9][0-9]{0,8}))?$/;
const defaultMinimum = "0.0.4";

export async function init(directory) {
 if(arguments.length!==1)throw Error('Expected a theme directory');
 const root=path.resolve(directory),key=path.basename(root);
 if(!/^[a-z][a-z0-9]*([._-][a-z0-9]+)*$/.test(key)||key.length>64||key==='reeflat-default')throw Error('Invalid extension identity');
 const manifest={format:1,minAppVersion:defaultMinimum,key,version:'1.0.0',name:{en:key,zh:key},runtime:'static',entry:null,maxInstances:null,operations:[],providedApis:[],apiDependencies:[],defaultViewKey:null,views:[],configuration:[],intervals:[],storage:null,dependencies:[],appearance:{entry:'theme.css',resources:['theme.css'],icons:{}}};
 await mkdir(root);
 await writeFile(path.join(root,'plugin.json'),JSON.stringify(manifest,null,2)+'\n',{flag:'wx'});
 await writeFile(path.join(root,'theme.css'),':root { --rf-accent: #39745a; }\n',{flag:'wx'});
}

async function appearanceSource(directory,market=false) {
 const root=path.resolve(directory);
 let total=0;
 async function read(name) {
  if(typeof name!=='string'||!/^[A-Za-z0-9._/-]+$/.test(name)||name.startsWith('/')||name.includes('..')||name.includes('//')||name.endsWith('/'))throw Error('Unsafe asset path');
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
 if(['operations','providedApis','apiDependencies','dependencies','configuration','intervals'].some(key=>Object.hasOwn(manifest,key)&&(!Array.isArray(manifest[key])||manifest[key].length)))throw Error('Static extensions cannot declare executable operations');
 if(typeof manifest.minAppVersion!=='string'||versionPattern.exec(manifest.minAppVersion)?.[0]!==manifest.minAppVersion)throw Error('Expected minAppVersion in x.y.z or x.y.z-rc.N format');
 const fields=['format','minAppVersion','key','version','name','description','runtime','entry','maxInstances','operations','providedApis','apiDependencies','defaultViewKey','views','configuration','intervals','storage','dependencies','appearance','url','author','readme','preview','appIcon','environments','files','collections'];
 for(const key of Object.keys(manifest))if(!fields.includes(key))throw Error('plugin.json: unexpected field '+key);
 const limit=256;
 if(manifest.runtime!=='static'||manifest.entry!==null||!appearance||!Array.isArray(appearance.resources)||!appearance.resources.length||appearance.resources.length>limit||!appearance.icons||typeof appearance.icons!=='object'||Array.isArray(appearance.icons))throw Error('Expected an inert extension manifest');
 const {entry,icons,resources}=appearance;
 if(!/^[a-z][a-z0-9]*([._-][a-z0-9]+)*$/.test(manifest.key)||manifest.key.length>64||manifest.key==='reeflat-default'||manifest.maxInstances!==null||manifest.storage!==null)throw Error('Invalid theme');
 if(Object.keys(appearance).length!==3||Object.keys(icons).length>limit||entry===null&&!Object.keys(icons).length)throw Error('Invalid theme content');
 if(entry!==null&&(typeof entry!=='string'||!entry.endsWith('.css')||!resources.includes(entry)))throw Error('Missing extension entry');
 for(const [key,name] of Object.entries(icons)){
  if(key.length>64||!/^[a-z][a-z0-9]*([._-][a-z0-9]+)*$/.test(key)||!resources.includes(name)||!/[.](svg|png|jpe?g|webp)$/.test(name))throw Error('Invalid semantic icon');
 }
 const display=displayPaths(manifest,market);
 if(resources.length+display.size>limit)throw Error('Resource count limit');
 const files=Object.create(null),metadata=Object.create(null);
 for(const name of [...resources,...display.keys()]){
  if(Object.hasOwn(files,name)||!display.has(name)&&(!/[.](css|svg|png|jpe?g|webp|woff2)$/.test(name)||entry===null&&/[.](css|woff2)$/.test(name)))throw Error('Invalid inert resource');
  const bytes=await read(name);files[name]=bytes;metadata[name]={size:bytes.length,sha256:createHash('sha256').update(bytes).digest('hex')};
 }
 checkDisplay(manifest,files,market);
 return {manifest:{...manifest,files:metadata},files};
}

export async function appearanceEnvelope(directory) {
 const {manifest,files}=await appearanceSource(directory);
 return {manifest,files:Object.fromEntries(Object.entries(files).map(([name,bytes])=>[name,bytes.toString('base64')]))};
}

export async function pack(directory,output,{market=false}={}) {
 const root=path.resolve(directory),target=path.resolve(output),relative=path.relative(root,target);
 if(!relative.startsWith('..'+path.sep)&&!path.isAbsolute(relative))throw Error('Package output must be outside the source directory');
 if(!target.toLowerCase().endsWith('.zip'))throw Error('Expected a .zip output');
 const {manifest,files}=await appearanceSource(root,market);
 const bytes=packageZip(manifest,files);
 await writeFile(target,bytes,{flag:'wx'});
}

if(process.argv[1]&&import.meta.url===pathToFileURL(process.argv[1]).href) {
 const [command,source,output]=process.argv.slice(2);
 if(command==='init'&&source&&process.argv.length===4)await init(source);
 else if(command==='build'&&source&&output&&process.argv.length===5)await pack(source,output);
 else throw Error('Usage: reeftheme init <directory> | reeftheme build <directory> <package.zip>');
}
