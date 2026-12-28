#!/usr/bin/env node
import {readFileSync,lstatSync,writeFileSync,renameSync,unlinkSync,mkdirSync,cpSync} from 'node:fs';
import {join,resolve,isAbsolute} from 'node:path';
import {createHash,randomUUID} from 'node:crypto';
import {crc32} from 'node:zlib';
import {spawnSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';

const kind=JSON.parse(readFileSync(new URL('package.json',import.meta.url))).name.split('/')[1];
const digest=bytes=>createHash('sha256').update(bytes).digest('hex');
const limit=4<<20;

function read(name){
  let path=process.cwd();
  for(const part of name.split('/')){
    if(!/^[a-zA-Z0-9_-]+(?:\.[a-zA-Z0-9_-]+)*$/.test(part))throw Error('Invalid path: '+name);
    path=join(path,part);
    if(lstatSync(path).isSymbolicLink())throw Error('Linked path: '+name);
  }
  const file=lstatSync(path);
  if(!file.isFile()||file.size>limit)throw Error('Invalid file: '+name);
  return readFileSync(path);
}

function service(bytes){
  const script=new TextDecoder('utf-8',{fatal:true}).decode(bytes);
  const header=/^\s*import\s*\{\s*([\w$]+(?:\s*,\s*[\w$]+)*)\s*\}\s*from\s*['"]@reeflat\/plugin['"]\s*;/.exec(script);
  if(!header)return bytes;
  const sdk=readFileSync(new URL('index.js',import.meta.url),'utf8');
  const symbols=header[1].split(',').map(name=>name.trim());
  const allowed=new Set([...sdk.matchAll(/^export (?:async )?(?:function|const) (\w+)/gm)].map(m=>m[1]));
  for(const name of symbols)if(!allowed.has(name))throw Error('Unknown export: '+name);
  return Buffer.from('const {'+symbols+'}=(()=>{\n'+sdk.replace(/^export /gm,'')+
    '\nreturn {'+symbols+'};\n})();\n'+script.slice(header[0].length));
}

function archive(){
  const manifest=JSON.parse(new TextDecoder('utf-8',{fatal:true}).decode(read('plugin.json')));
  const paths=manifest.files;
  if(!Array.isArray(paths)||paths.length>256)throw Error('Expected files array');
  const members=new Map();
  manifest.files=Object.create(null);
  let size=0;
  for(const path of [...paths].sort()){
    if(typeof path!=='string'||path==='plugin.json'||members.has(path))throw Error('Invalid file list');
    const raw=read(path);
    const bytes=path===manifest.entry && manifest.runtime==='ecmascript'?service(raw):raw;
    size+=bytes.length;
    if(size>limit)throw Error('Package too large');
    members.set(path,bytes);
    manifest.files[path]={size:bytes.length,sha256:digest(bytes)};
  }
  members.set('plugin.json',Buffer.from(JSON.stringify(manifest)));
  const body=[],directory=[];
  let offset=0;
  for(const path of [...members.keys()].sort()){
    const bytes=members.get(path),name=Buffer.from(path);
    const local=Buffer.alloc(30);
    local.writeUInt32LE(0x04034b50);
    local.writeUInt16LE(20,4);
    local.writeUInt16LE(33,12);
    local.writeUInt32LE(crc32(bytes),14);
    local.writeUInt32LE(bytes.length,18);
    local.writeUInt32LE(bytes.length,22);
    local.writeUInt16LE(name.length,26);
    const entry=Buffer.alloc(46);
    entry.writeUInt32LE(0x02014b50);
    entry.writeUInt16LE(0x0314,4);
    local.copy(entry,6,4);
    entry.writeUInt32LE(0o100644*65536,38);
    entry.writeUInt32LE(offset,42);
    body.push(local,name,bytes);
    directory.push(entry,name);
    offset+=30+name.length+bytes.length;
  }
  const central=Buffer.concat(directory),end=Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50);
  end.writeUInt16LE(members.size,8);
  end.writeUInt16LE(members.size,10);
  end.writeUInt32LE(central.length,12);
  end.writeUInt32LE(offset,16);
  return Buffer.concat([...body,central,end]);
}
function run(command,path,...extra){
  if(extra.length||!['init','check','pack','inspect'].includes(command)||path&&!['init','inspect'].includes(command))
    throw Error('Expected init [directory], check, pack or inspect [archive]');
  if(command==='init'){
    const target=resolve(path||'sample-'+kind);
    mkdirSync(target);
    cpSync(fileURLToPath(new URL('sample/',import.meta.url)),target,{recursive:true,force:false});
    return;
  }
  const verifier=process.env.REEFLAT_VERIFIER;
  if(!verifier||!isAbsolute(verifier))throw Error('Set REEFLAT_VERIFIER to the absolute verifier path');
  const input=command==='inspect'?read(path||'package.zip'):archive();
  const child=spawnSync(verifier,['--market','-'],{input,timeout:30000,encoding:'utf8',windowsHide:true});
  if(child.error)throw child.error;
  const report=JSON.parse(child.stdout);
  if(child.status!==0||!report.ok){
    console.log(JSON.stringify(report));
    process.exitCode=1;
    return;
  }
  if(report.kind!==kind||report.packageSha256!==digest(input))throw Error('Package kind or digest mismatch');
  if(command==='pack'){
    const staged='.package-'+randomUUID();
    writeFileSync(staged,input,{flag:'wx'});
    try{renameSync(staged,'package.zip');}
    catch(error){unlinkSync(staged);throw error;}
  }
  console.log(JSON.stringify(report));
}
try{run(...process.argv.slice(2));}
catch(error){
  console.error(JSON.stringify({ok:false,diagnostics:[{code:'author_input',path:'',message:error.message}]}));
  process.exitCode=1;
}
