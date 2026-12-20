import {brotliCompressSync,gzipSync} from 'node:zlib';
import {createHash} from 'node:crypto';
import {mkdir,readFile,writeFile,copyFile,cp} from 'node:fs/promises';
import {dirname,join,resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {emojiKey,emojiShard} from '../../sdk/plugin/emoji-id.js';

const directory=dirname(fileURLToPath(import.meta.url));
const ui=resolve(directory,'../../apps/ui');
const generated=join(ui,'generated-emoji');
const pictures=join(generated,'_reeflat-emoji');
const digest=bytes=>createHash('sha256').update(bytes).digest('hex');
const read=async name=>JSON.parse(await readFile(join(directory,'node_modules',name),'utf8'));
const flatten=items=>items.flatMap(entry=>[entry,...(entry.skins??[]).map(skin=>({...skin,group:entry.group}))]);
const iconName=label=>label.toLowerCase().replace(/[’']/g,'').replace(/[^a-z0-9]+/g,'-').replace(/-skin-tone/g,'').replace(/^-|-$/g,'');
const license=await readFile(join(directory,'emoji.txt'));
if(digest(license)!=='54c4bed5c744527d98c1851a47d213aaa6b36e083552447edd06d3a0c73c68f3')throw Error('Emoji license mismatch');
const keys=JSON.parse(await readFile(join(ui,'emoji-keys.json'),'utf8'));
const catalogDigest='cc50d1cfeb5c1db54dd948940ce843ec25ba877cff07a8839bb84c97be2dd421';
const manifestDigest='b142917eaa8edd31875c7812d47c10758723cbf53e1dad5818b93db6a3cc2c8d';
const imagePath=key=>emojiShard(key)+'/'+key+'.webp';
async function generate(){
  const {default:sharp}=await import('sharp');
  const icons=await read('@iconify-json/fluent-emoji/icons.json');
  const english=flatten(await read('emojibase-data/en/data.json'));
  const chinese=new Map(flatten(await read('emojibase-data/zh/data.json')).map(entry=>[entry.hexcode,entry]));
  const entries=[],hashes={},seen=new Set();
  let bytes=0;
  for(const entry of english){
    const icon=icons.icons[iconName(entry.label)],key=emojiKey(entry.emoji);
    if(!icon||seen.has(key))continue;
    if(/<script|<foreignObject|\bon[a-z]+\s*=|(?:https?:|javascript:|data:)/i.test(icon.body))throw Error('Unsafe emoji '+key);
    const svg='<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 '+(icon.width??icons.width??32)+' '+(icon.height??icons.height??32)+'">'+icon.body+'</svg>';
    const rendered=await sharp(Buffer.from(svg)).resize(96,96).webp({quality:86}).toBuffer();
    const path=imagePath(key),local=chinese.get(entry.hexcode);
    await mkdir(dirname(join(pictures,path)),{recursive:true});
    await writeFile(join(pictures,path),rendered);
    seen.add(key);
    bytes+=rendered.length;
    hashes[path]=digest(rendered);
    entries.push({value:entry.emoji,key,name:entry.label,zh:local?.label??entry.label,keywords:[...(entry.tags??[]),...(local?.tags??[])].join(' '),group:entry.group??8});
  }
  const catalog=JSON.stringify(entries)+'\n';
  const manifest=JSON.stringify({format:'reeflat-emoji-v1',count:entries.length,bytes,sha256:hashes})+'\n';
  if(seen.size!==keys.length||keys.some(key=>!seen.has(key))||bytes>24*1024*1024||digest(catalog)!==catalogDigest||digest(manifest)!==manifestDigest)throw Error('Emoji assets mismatch '+digest(catalog)+' '+digest(manifest));
  await writeFile(join(generated,'emoji-catalog.json'),catalog);
  await writeFile(join(generated,'license.json'),JSON.stringify(license.toString('utf8'))+'\n');
  await writeFile(join(generated,'manifest.json'),manifest);
}
if(process.argv.length===2)await generate();
const manifest=await readFile(join(generated,'manifest.json'));
if(digest(manifest)!==manifestDigest||digest(await readFile(join(generated,'emoji-catalog.json')))!==catalogDigest)throw Error('Invalid emoji catalog');
const {sha256,count,bytes}=JSON.parse(manifest);
if(count!==keys.length||count!==2867)throw Error('Invalid emoji coverage');
for(const key of keys){
  const path=imagePath(key);
  if(digest(await readFile(join(pictures,path)))!==sha256[path])throw Error('Invalid emoji '+key);
}
for(const target of process.argv.slice(2)){
  const output=join(resolve(target),'assets');
  await cp(pictures,join(output,'_reeflat-emoji'),{recursive:true});
  await copyFile(join(directory,'emoji.txt'),join(output,'emoji.txt'));
  const index=join(resolve(target),'index.html');
  const html=await readFile(index,'utf8').catch(error=>{if(error.code!=='ENOENT')throw error;});
  if(html!==undefined){
    const notices=[['QuickJS','crates/reeflat-runner/LICENSE.quickjs'],['fastSchema','crates/reeflat-runner/LICENSE.fastSchema'],['Swagger UI','crates/reeflat-sync/src/docs/LICENSE'],['Emoji','apps/ui/messages/EMOJI_LICENSES.txt']];
    const rows=await Promise.all(notices.map(async([name,path])=>[name,await readFile(resolve(directory,'../..',path),'utf8')]));
    await writeFile(join(output,'_reeflat-licenses.json'),JSON.stringify(rows));
    const match=html.match(/id="nsh-app">([^<]+)<\/script>/);
    if(!match)throw Error('Missing NSH asset map');
    const app=JSON.parse(match[1]);
    for(const key of keys){
      const path='_reeflat-emoji/'+imagePath(key);
      app.assets[path]='assets/'+path;
    }
    const page=html.replace(match[1],()=>JSON.stringify(app).replaceAll('<','\\u003c'));
    await writeFile(index,page);
    await writeFile(index+'.gz',gzipSync(page));
    await writeFile(index+'.br',brotliCompressSync(page));
  }
}
console.log(JSON.stringify({count,bytes,catalogDigest,manifestDigest,license:digest(license)}));
