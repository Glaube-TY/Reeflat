import {readFile,writeFile} from 'node:fs/promises';
import {fileURLToPath} from 'node:url';
import sharp from 'sharp';

export async function writeDesktopIcon(target){
 const source=Buffer.from((await readFile(fileURLToPath(new URL('../icon/reeflat-mark.svg',import.meta.url)),'utf8')).replaceAll('currentColor','#2d85f2')),sizes=[16,24,32,48,64,128,256];
 const images=await Promise.all(sizes.map(size=>sharp(source).resize(size,size).png().toBuffer()));
 const header=Buffer.alloc(6+16*images.length);header.writeUInt16LE(1,2);header.writeUInt16LE(images.length,4);
 let offset=header.length;
 images.forEach((bytes,index)=>{
  const at=6+16*index,size=sizes[index];header[at]=size===256?0:size;header[at+1]=header[at];
  header.writeUInt16LE(1,at+4);header.writeUInt16LE(32,at+6);header.writeUInt32LE(bytes.length,at+8);header.writeUInt32LE(offset,at+12);offset+=bytes.length;
 });
 await writeFile(target,Buffer.concat([header,...images]));
}
