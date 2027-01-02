import { createRequire } from 'node:module'
import { readFile, writeFile, mkdir } from 'node:fs/promises'
import { resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import assert from 'node:assert/strict'

const sharp = createRequire(new URL('../emoji/package.json',import.meta.url))('sharp')
const root = fileURLToPath(new URL('../../',import.meta.url))
const generate = process.argv[2] === '--render'
const folder = generate ? resolve(root,'deploy/fnos') : resolve(process.argv[2] || 'deploy/fnos')
const vector = (await readFile(resolve(root,'apps/ui/icons/reeflat-logo.svg'),'utf8')).replace('currentColor','#2D85F2')
if (generate) await mkdir(resolve(folder,'app/ui/images'),{ recursive:true })
const trimmed = await sharp(Buffer.from(vector),{density:144}).trim().png().toBuffer()
for (const size of [64,256]) {
  const edge = Math.round(size*.86)
  const mark = await sharp(trimmed).resize(edge,edge,{fit:'inside'}).png().toBuffer()
  const expected = await sharp({create:{width:size,height:size,channels:4,background:'#00000000'}})
    .composite([{input:mark,gravity:'centre'}]).toColourspace('srgb').png().toBuffer()
  for (const name of [size === 64 ? 'ICON.PNG' : 'ICON_256.PNG',`app/ui/images/icon_${size}.png`]) {
    const path = resolve(folder,name)
    if (generate) await writeFile(path,expected,{flag:'wx'})
    const file = await readFile(path)
    assert(file.length<=1024*1024)
    const image = sharp(file,{limitInputPixels:size*size,failOn:'warning'})
    const info = await image.metadata()
    assert.deepEqual([info.format,info.width,info.height,info.space,info.hasAlpha],['png',size,size,'srgb',true])
    const pixels = await image.raw().toBuffer()
    assert.deepEqual(pixels,await sharp(expected).raw().toBuffer())
    let left = size, right = size
    for (let offset=3;offset<pixels.length;offset+=4) {
      if (!pixels[offset]) continue
      const x = (offset>>2)%size
      left = Math.min(left,x)
      right = Math.min(right,size-1-x)
    }
    assert(left>0 && left<size/2 && Math.abs(left-right)<=2,name)
    console.log(name,{left,right})
  }
}
console.log('Four transparent sRGB icons match the brand vector')
