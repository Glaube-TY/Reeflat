import {readFile, writeFile} from 'node:fs/promises';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {normalizePath} from 'vite';

const hostDirectory=fileURLToPath(new URL('../packages/i18n/',import.meta.url));
const sdkDirectory=fileURLToPath(new URL('../sdk/plugin/',import.meta.url));
const languageFiles=['en.json','zh.json'];
const placeholders=phrase=>Array.from(phrase.matchAll(/\{(\d+)\}/g),match=>match[1]).sort().join(',');

export async function readLocalePacks(directory,plugin){
 const [en,zh]=await Promise.all(languageFiles.map(async file=>JSON.parse(await readFile(join(directory,file),'utf8'))));
 for(const key of new Set([...Object.keys(en),...Object.keys(zh)])){
  if(plugin&&!key.startsWith(plugin+'.'))throw Error('Translation is outside '+plugin+': '+key);
  if(typeof en[key]!=='string'||typeof zh[key]!=='string'||placeholders(en[key])!==placeholders(zh[key]))throw Error('Invalid translation in '+directory+': '+key);
 }
 return {en,zh};
}

export function scopedHostMessages(namespace){
 const files=new Map(languageFiles.map(file=>[normalizePath(join(hostDirectory,file)),file.slice(0,-5)]));
 return {name:'reeflat-scoped-host-i18n',enforce:'pre',async load(id){
  const language=files.get(id);
  if(!language)return;
  const packs=await readLocalePacks(hostDirectory);
  return JSON.stringify(Object.fromEntries(Object.entries(packs[language]).filter(([key])=>key.startsWith(namespace+'.'))));
 }};
}

async function writeOrCheckControlLabels(mode){
 const packs=await readLocalePacks(hostDirectory);
 const controls=await Promise.all(['ui.js','emoji.js'].map(file=>readFile(join(sdkDirectory,file),'utf8')));
 const keys=[...new Set(controls.flatMap(source=>Array.from(source.matchAll(/['"](sdk\.[\w.]+)['"]/g),match=>match[1])))].sort();
 for(const key of keys)if(!Object.hasOwn(packs.en,key))throw Error('Missing SDK control label: '+key);
 const select=pack=>JSON.stringify(Object.fromEntries(keys.map(key=>[key,pack[key]])),null,2);
 const generated="import {createMessages} from './i18n.mjs';\n\nexport const {translate} = createMessages(\n"+select(packs.en)+',\n'+select(packs.zh)+',\n);\n';
 const file=join(sdkDirectory,'ui-text.js');
 if(mode==='--write')await writeFile(file,generated);
 else if(await readFile(file,'utf8')!==generated)throw Error('SDK control labels are stale; run node tool/i18n-build.mjs --write');
 console.log('Verified SDK control labels: '+keys.length);
}

if(import.meta.main){
 const mode=process.argv[2];
 if(process.argv.length!==3||!['--write','--check'].includes(mode))throw Error('Use --write or --check');
 await writeOrCheckControlLabels(mode);
}
