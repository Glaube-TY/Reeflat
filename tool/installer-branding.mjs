import {readFile,writeFile} from 'node:fs/promises';
import {join} from 'node:path';
import sharp from 'sharp';

export function bitmap24(rgb,width,height){
 const stride=(width*3+3)&~3;
 const bytes=Buffer.alloc(54+stride*height);
 bytes.write('BM');
 for(const [offset,value] of [[2,bytes.length],[10,54],[14,40],[18,width],[22,height],[34,stride*height]])bytes.writeUInt32LE(value,offset);
 bytes.writeUInt16LE(1,26);
 bytes.writeUInt16LE(24,28);
 for(let y=0;y<height;y++){
  for(let x=0;x<width;x++){
   const source=(y*width+x)*3,target=54+(height-1-y)*stride+x*3;
   bytes[target]=rgb[source+2];
   bytes[target+1]=rgb[source+1];
   bytes[target+2]=rgb[source];
  }
 }
 return bytes;
}

export async function writeInstallerBranding(directory){
 const mark=await readFile(new URL('../icon/reeflat-mark.svg',import.meta.url),'utf8');
 const logo=(x,y,size,color)=>mark.replace('<svg ',`<svg x="${x}" y="${y}" width="${size}" height="${size}" `).replace('currentColor',color);
 const render=async(name,width,height,body)=>{
  const drawing=Buffer.from(`<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="${width*4}" height="${height*4}" viewBox="0 0 ${width} ${height}">${body}</svg>`);
  const artwork=sharp(drawing).resize(width,height).removeAlpha();
  const rgb=await artwork.clone().raw().toBuffer();
  await writeFile(join(directory,name+'.bmp'),bitmap24(rgb,width,height));
  await artwork.png().toFile(join(directory,name+'.png'));
 };
 await render('nsis-header',150,57,`<rect width="150" height="57" fill="#F7F9FC"/>
  <path fill="#E2E8F0" d="M0 56h150v1H0z"/>${logo(101,11,34,'#1E3A5F')}`);
 await render('nsis-sidebar',164,314,`<defs>
  <linearGradient id="sea" x2="0" y2="1"><stop stop-color="#1E3A5F"/><stop offset="1" stop-color="#245396"/></linearGradient>
  <path id="e" d="M0 0h11C11-9 0-9 0 0S9 8 11 5"/>
 </defs>
 <rect width="164" height="314" fill="url(#sea)"/>
 <g fill="none" stroke="#B7D9FF" stroke-opacity=".12">
 ${Array.from({length:8},(_,i)=>`<path d="M-15 ${228+i*8} C50 ${193+i*6} 102 ${315-i*2} 188 ${224+i*9}"/>`).join('')}
 </g>
 ${logo(48,74,68,'white')}
 <g transform="translate(39 164)" stroke="white" fill="none" stroke-width="2.3" stroke-linejoin="round">
 <path d="M0 8V-10H7C15-10 15 1 7 1H0M7 1l6 7"/>
 <use xlink:href="#e" x="16" y="1"/><use xlink:href="#e" x="31" y="1"/>
 <path d="M48 8V-6Q48-12 54-10M45-4H53M57-11V8M72-5V8M72 1.5C72-7 61-7 61 1.5S72 10 72 1.5M79-9V4Q79 9 85 7M76-4H85"/>
 </g>`);
}
