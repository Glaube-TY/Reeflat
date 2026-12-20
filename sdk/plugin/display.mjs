import {crc32, inflateSync} from 'node:zlib';
import {extname} from 'node:path';

const invalid=field=>{throw Error('plugin.json: invalid '+field);};
const object=value=>value!==null&&typeof value==='object'&&!Array.isArray(value);
const text=value=>typeof value==='string'&&value.isWellFormed()&&value.trim().length>0;

export function displayPaths(manifest,market=false){
 const {url,author,readme,preview,appIcon,version,name,description,minAppVersion}=manifest;
 if(version!==undefined&&(!text(version)||version.length>64||!/^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/.test(version)))invalid('version');
 if(!object(name)||Object.keys(name).length!==2||!['zh','en'].every(key=>text(name[key])&&name[key].length<=128))invalid('name');
 if(description!==undefined&&(!object(description)||Object.keys(description).length!==2||!['zh','en'].every(key=>text(description[key])&&Buffer.byteLength(description[key])<=(market?512:4096))))invalid('description');
 if(url!==undefined){
  const repository=text(url)&&/^https:\/\/github\.com\/([A-Za-z0-9](?:[A-Za-z0-9-]{0,37}[A-Za-z0-9])?)\/([A-Za-z0-9_.-]{1,100})$/.exec(url);
  if(!repository||repository[1].includes('--')||['.','..'].includes(repository[2]))invalid('url');
 }
 if(author!==undefined&&(!text(author)||[...author.trim()].length>80||/[\p{Cc}\p{Bidi_Control}\u2028\u2029]/u.test(author)))invalid('author');
 if(market&&(!url||!author||!description||!readme||!appIcon||!version||version==='0.0.0'||!minAppVersion))invalid('marketplace metadata');
 const assets=new Map();
 function add(path,field,extensions){
  if(!text(path)||path.length>240||!/^[A-Za-z0-9_/-]+(?:\.[A-Za-z0-9_-]+)*$/.test(path)||
     path.split('/').some(part=>!part||/^(con|prn|aux|nul|com[0-9]|lpt[0-9])(?:\.|$)/i.test(part))||
     !extensions.includes(extname(path))||assets.has(path)||manifest.entry===path||manifest.views?.some(view=>view.entry===path))invalid(field);
  assets.set(path,field);
 }
 if(readme!==undefined){
  if(!object(readme)||readme.default!=='README.md'||Object.keys(readme).some(key=>!['zh','en','default'].includes(key)))invalid('readme');
  for(const path of Object.values(readme))add(path,'readme',['.md']);
 }
 if(appIcon!==undefined)add(appIcon,'appIcon',market?['.webp','.png']:['.webp','.png','.svg']);
 if(preview!==undefined)add(preview,'preview',['.webp','.png','.jpg','.jpeg']);
 return assets;
}

export function checkDisplay(manifest,files,market=false){
 if(!manifest.version)invalid('version');
 let total=0;
 for(const [path,field] of displayPaths(manifest,market)){
  const bytes=files[path];
  const limit={readme:64,appIcon:256,preview:768}[field]*1024;
  if(!bytes?.length||bytes.length>limit||(total+=bytes.length)>1024*1024)invalid(field);
  const extension=extname(path);
  if(field==='readme'||extension==='.svg'){
   const content=new TextDecoder('utf-8',{fatal:true}).decode(bytes);
   if(extension==='.svg'&&!/^\s*(?:<\?xml[^>]*>\s*)?(?:<!--[\s\S]*?-->\s*)*<svg(?:\s|\/?>)/.test(content))invalid(field);
   continue;
  }
  const [width,height]=extension==='.png'?pngSize(bytes):extension==='.webp'?webpSize(bytes):jpegSize(bytes);
  if(!width||!height||(field==='appIcon'?width!==height||width<128||width>512:Math.max(width,height)>2048||width*height>3000000))invalid(field);
 }
}

function pngSize(bytes){
 if(bytes.length<33||bytes.toString('hex',0,8)!=='89504e470d0a1a0a'||bytes.toString('latin1',12,16)!=='IHDR'||bytes.readUInt32BE(8)!==13)invalid('PNG');
 const width=bytes.readUInt32BE(16),height=bytes.readUInt32BE(20),image=[];
 if(!width||!height||width>2048||height>2048||width*height>3000000)invalid('PNG');
 for(let offset=8;offset+12<=bytes.length;){
  const size=bytes.readUInt32BE(offset),kind=bytes.toString('latin1',offset+4,offset+8),end=offset+8+size;
  if(end+4>bytes.length||['acTL','fcTL','fdAT'].includes(kind)||crc32(bytes.subarray(offset+4,end))!==bytes.readUInt32BE(end))invalid('PNG');
  if(kind==='IDAT')image.push(bytes.subarray(offset+8,end));
  offset=end+4;
  if(kind==='IEND'&&offset===bytes.length&&!size&&image.length){
   const channels={0:1,2:3,3:1,4:2,6:4}[bytes[25]],depth=bytes[24];
   if(!channels||![1,2,4,8,16].includes(depth)||bytes[26]||bytes[27]||bytes[28]>1)invalid('PNG');
   const raw=inflateSync(Buffer.concat(image),{maxOutputLength:25*1024*1024});
   if(!raw.length||!bytes[28]&&raw.length!==(Math.ceil(width*channels*depth/8)+1)*height)invalid('PNG');
   return [width,height];
  }
 }
 invalid('PNG');
}

function checkExif(bytes){
 if(bytes.toString('latin1',0,6)==='Exif\0\0')bytes=bytes.subarray(6);
 const order=bytes.toString('latin1',0,2);
 if(!['II','MM'].includes(order)||bytes.length<8)invalid('EXIF');
 const short=offset=>order==='II'?bytes.readUInt16LE(offset):bytes.readUInt16BE(offset);
 const offset=order==='II'?bytes.readUInt32LE(4):bytes.readUInt32BE(4);
 if(short(2)!==42||offset<8||offset+2>bytes.length)invalid('EXIF');
 const count=short(offset);
 if(offset+2+12*count>bytes.length)invalid('EXIF');
 for(let index=0;index<count;index++)if(short(offset+2+index*12)===0x8825)invalid('EXIF GPS');
}

function jpegSize(bytes){
 if(bytes.length<4||bytes.readUInt16BE()!==0xffd8)invalid('JPEG');
 let width,height,scan=false;
 for(let offset=2;offset<bytes.length;){
  if(bytes[offset++]!==255)continue;
  while(bytes[offset]===255)offset++;
  const marker=bytes[offset++];
  if(marker===217&&offset===bytes.length&&scan)return [width,height];
  if(marker===0||marker>=208&&marker<=215)continue;
  if(offset+2>bytes.length)invalid('JPEG');
  const size=bytes.readUInt16BE(offset);
  if(size<2||offset+size>bytes.length)invalid('JPEG');
  if(marker===225&&bytes.toString('latin1',offset+2,offset+6)==='Exif')checkExif(bytes.subarray(offset+2,offset+size));
  if([192,193,194].includes(marker)){
   if(width||size<8)invalid('JPEG');
   height=bytes.readUInt16BE(offset+3);width=bytes.readUInt16BE(offset+5);
  }
  if(marker===218)scan=true;
  offset+=size;
 }
 invalid('JPEG');
}

function webpSize(bytes){
 if(bytes.length<20||bytes.toString('latin1',0,4)!=='RIFF'||bytes.toString('latin1',8,12)!=='WEBP'||bytes.readUInt32LE(4)!==bytes.length-8)invalid('WebP');
 let width,height,canvasWidth,canvasHeight;
 for(let offset=12;offset<bytes.length;){
  if(offset+8>bytes.length)invalid('WebP');
  const kind=bytes.toString('latin1',offset,offset+4),size=bytes.readUInt32LE(offset+4);
  const chunk=bytes.subarray(offset+8,offset+8+size);
  offset+=8+size+size%2;
  if(offset>bytes.length||kind==='ANIM'||kind==='ANMF')invalid('WebP');
  if(kind==='EXIF')checkExif(chunk);
  if(kind==='VP8X'){
   if(size!==10||offset!==30||chunk[0]&2)invalid('WebP');
   canvasWidth=1+chunk.readUIntLE(4,3);canvasHeight=1+chunk.readUIntLE(7,3);
  }
  if(kind==='VP8 '){
   if(width||size<=10||chunk[0]&1||chunk.readUIntBE(3,3)!==0x9d012a||chunk.readUIntLE(0,3)>>>5>size-10)invalid('WebP');
   width=chunk.readUInt16LE(6)&16383;height=chunk.readUInt16LE(8)&16383;
  }
  if(kind==='VP8L'){
   if(width||size<=5||chunk[0]!==47||chunk[4]&224)invalid('WebP');
   const bits=chunk.readUInt32LE(1);
   width=1+(bits&16383);height=1+((bits>>>14)&16383);
  }
 }
 if(canvasWidth&&(width!==canvasWidth||height!==canvasHeight))invalid('WebP');
 return [width,height];
}
