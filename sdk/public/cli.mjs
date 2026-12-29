#!/usr/bin/env node
import {readFileSync,lstatSync,fstatSync,openSync,readSync,writeSync,closeSync,renameSync,unlinkSync,mkdirSync,cpSync} from 'node:fs';
import {join,resolve,isAbsolute} from 'node:path';
import {tmpdir} from 'node:os';
import {createHash,randomUUID} from 'node:crypto';
import {crc32} from 'node:zlib';
import {spawnSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';

const kind=JSON.parse(readFileSync(new URL('package.json',import.meta.url))).name.split('/')[1];
const block=Buffer.allocUnsafe(256<<10);
const marker=0xffffffff;

function source(name){
  let path=process.cwd();
  for(const part of name.split('/')){
    if(!/^[a-zA-Z0-9_-]+(?:\.[a-zA-Z0-9_-]+)*$/.test(part))throw Error('Invalid path: '+name);
    path=join(path,part);
    if(lstatSync(path).isSymbolicLink())throw Error('Linked path: '+name);
  }
  const file=lstatSync(path);
  if(!file.isFile()||!Number.isSafeInteger(file.size))throw Error('Invalid file: '+name);
  return {path,file};
}

function scan(name,consume,maximum=Number.MAX_SAFE_INTEGER){
  const {path,file}=source(name);
  if(file.size>maximum){
    if(name==='plugin.json')throw Error('Manifest exceeds 128 KiB');
    throw Object.assign(Error('Keep the entry script within 1 MiB. Move static content to resources.'),{code:'entry_script_too_large'});
  }
  const fd=openSync(path,'r');
  try{
    const opened=fstatSync(fd);
    const changed=()=>Error('File changed during packaging: '+name);
    if(opened.dev!==file.dev||opened.ino!==file.ino||opened.size!==file.size||!opened.isFile())throw changed();
    const hash=createHash('sha256');
    let crc=0;
    for(let remaining=file.size;remaining>0;){
      const count=readSync(fd,block,0,Math.min(remaining,block.length));
      if(!count)throw changed();
      const bytes=block.subarray(0,count);
      hash.update(bytes);
      crc=crc32(bytes,crc);
      consume?.(bytes);
      remaining-=count;
    }
    if(fstatSync(fd).size!==file.size)throw changed();
    return {size:file.size,sha256:hash.digest('hex'),crc};
  }finally{
    closeSync(fd);
  }
}

function readSmall(name,maximum){
  const chunks=[];
  scan(name,bytes=>chunks.push(Buffer.from(bytes)),maximum);
  return Buffer.concat(chunks);
}

function generated(bytes){
  return {size:bytes.length,sha256:createHash('sha256').update(bytes).digest('hex'),crc:crc32(bytes),bytes};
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

function zip64(fields){
  if(!fields.length)return Buffer.alloc(0);
  const extra=Buffer.alloc(4+8*fields.length);
  extra.writeUInt16LE(1);
  extra.writeUInt16LE(extra.length-4,2);
  fields.forEach((value,index)=>extra.writeBigUInt64LE(BigInt(value),4+8*index));
  return extra;
}

function archive(fd){
  const manifest=JSON.parse(new TextDecoder('utf-8',{fatal:true}).decode(readSmall('plugin.json',128<<10)));
  const paths=manifest.files;
  if(!Array.isArray(paths)||paths.length>256)throw Error('Expected files array');
  const members=new Map();
  manifest.files=Object.create(null);
  for(const path of [...paths].sort()){
    if(typeof path!=='string'||path==='plugin.json'||members.has(path))throw Error('Invalid file list');
    const member=path===manifest.entry && manifest.runtime==='ecmascript'
      ?generated(service(readSmall(path,1<<20))):scan(path);
    members.set(path,member);
    manifest.files[path]={size:member.size,sha256:member.sha256};
  }
  members.set('plugin.json',generated(Buffer.from(JSON.stringify(manifest))));
  const directory=[];
  const hash=createHash('sha256');
  let offset=0;
  function write(bytes){
    if(!Number.isSafeInteger(offset+bytes.length))throw Error('Archive offset out of range');
    for(let start=0;start<bytes.length;){
      const written=writeSync(fd,bytes,start,bytes.length-start);
      if(!written)throw Error('Incomplete archive write');
      start+=written;
    }
    hash.update(bytes);
    offset+=bytes.length;
  }
  for(const path of [...members.keys()].sort()){
    const member=members.get(path),name=Buffer.from(path);
    const lengths=member.size>=marker?[member.size,member.size]:[];
    const localExtra=zip64(lengths);
    const entryExtra=zip64(offset>=marker?[...lengths,offset]:lengths);
    const version=entryExtra.length?45:20;
    const local=Buffer.alloc(30);
    local.writeUInt32LE(0x04034b50);
    local.writeUInt16LE(version,4);
    local.writeUInt16LE(33,12);
    local.writeUInt32LE(member.crc,14);
    local.writeUInt32LE(Math.min(member.size,marker),18);
    local.writeUInt32LE(Math.min(member.size,marker),22);
    local.writeUInt16LE(name.length,26);
    local.writeUInt16LE(localExtra.length,28);
    const entry=Buffer.alloc(46);
    entry.writeUInt32LE(0x02014b50);
    entry.writeUInt16LE(0x0300+version,4);
    local.copy(entry,6,4);
    entry.writeUInt16LE(entryExtra.length,30);
    entry.writeUInt32LE(0o100644*65536,38);
    entry.writeUInt32LE(Math.min(offset,marker),42);
    directory.push(entry,name,entryExtra);
    write(local);
    write(name);
    write(localExtra);
    if(member.bytes)write(member.bytes);
    else if(scan(path,write).sha256!==member.sha256)throw Error('File changed during packaging: '+path);
  }
  const position=offset;
  for(const record of directory)write(record);
  const length=offset-position;
  if(position>=marker){
    const end64=Buffer.alloc(76);
    end64.writeUInt32LE(0x06064b50);
    end64.writeBigUInt64LE(44n,4);
    end64.writeUInt16LE(0x032d,12);
    end64.writeUInt16LE(45,14);
    end64.writeBigUInt64LE(BigInt(members.size),24);
    end64.writeBigUInt64LE(BigInt(members.size),32);
    end64.writeBigUInt64LE(BigInt(length),40);
    end64.writeBigUInt64LE(BigInt(position),48);
    end64.writeUInt32LE(0x07064b50,56);
    end64.writeBigUInt64LE(BigInt(offset),64);
    end64.writeUInt32LE(1,72);
    write(end64);
  }
  const end=Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50);
  end.writeUInt16LE(members.size,8);
  end.writeUInt16LE(members.size,10);
  end.writeUInt32LE(length,12);
  end.writeUInt32LE(Math.min(position,marker),16);
  write(end);
  return hash.digest('hex');
}

function verify(verifier,market,path,expected){
  const child=spawnSync(verifier,market?['--market',path]:[path],{encoding:'utf8',windowsHide:true,stdio:['ignore','pipe','pipe']});
  if(child.error)throw child.error;
  const report=JSON.parse(child.stdout);
  if(child.status!==0||!report.ok){
    console.log(JSON.stringify(report));
    process.exitCode=1;
    return;
  }
  if(report.kind!==kind||report.packageSha256!==expected)throw Error('Package kind or digest mismatch');
  return report;
}

function run(command,...args){
  const market=!args.includes('--local');
  const mode=args.indexOf(market?'--market':'--local');
  if(mode>=0 && command!=='init')args.splice(mode,1);
  const [path]=args;
  if(args.length>1||!['init','check','pack','inspect'].includes(command)||path&&!['init','inspect'].includes(command)||path?.startsWith('--'))
    throw Error('Expected init [directory], check, pack or inspect [archive]. Use --local for private packages.');
  if(command==='init'){
    const target=resolve(path||'sample-'+kind);
    mkdirSync(target);
    cpSync(fileURLToPath(new URL('sample/',import.meta.url)),target,{recursive:true,force:false});
    return;
  }
  const verifier=process.env.REEFLAT_VERIFIER;
  if(!verifier||!isAbsolute(verifier))throw Error('Set REEFLAT_VERIFIER to the absolute verifier path');
  if(command==='inspect'){
    const name=path||'package.zip';
    const report=verify(verifier,market,resolve(name),scan(name).sha256);
    if(report)console.log(JSON.stringify(report));
    return;
  }
  const staged=resolve(command==='pack'?process.cwd():tmpdir(),'.package-'+randomUUID());
  const fd=openSync(staged,'wx',0o600);
  let published=false;
  try{
    let expected;
    try{expected=archive(fd);}
    finally{closeSync(fd);}
    const report=verify(verifier,market,staged,expected);
    if(!report)return;
    if(command==='pack'){
      renameSync(staged,'package.zip');
      published=true;
    }
    console.log(JSON.stringify(report));
  }finally{
    if(!published)unlinkSync(staged);
  }
}
try{run(...process.argv.slice(2));}
catch(error){
  const code=error.code==='entry_script_too_large'?error.code:'author_input';
  console.error(JSON.stringify({ok:false,diagnostics:[{code,path:'',message:error.message}]}));
  process.exitCode=1;
}
