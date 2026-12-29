import assert from 'node:assert/strict';
import {readFileSync,writeFileSync,mkdirSync,cpSync,existsSync} from 'node:fs';
import {resolve,join} from 'node:path';
import {pathToFileURL} from 'node:url';
import * as internal from '../plugin/index.js';
import {light,dark,iconNames} from '../../tools/theme.mjs';

const read=file=>readFileSync(new URL(file,import.meta.url),'utf8');
const destination=resolve(process.argv[2]||'.');
mkdirSync(destination);
const groups=JSON.parse(read('symbols.json'));
const names=Object.values(groups.public).flat();
assert.equal(Object.keys(internal).length,142);
assert.deepEqual([...names,...Object.values(groups.internal).flat()].sort(),Object.keys(internal).sort());
const runner=read('../../crates/reeflat-runner/src/service.js');
const codes=[...runner.match(/const failureCodes = new Set\(\[(.*?)\]/)[1].matchAll(/'([^']+)'/g)].map(match=>match[1]);
assert.equal(new Set(codes).size,16);
const union=keys=>keys.map(key=>JSON.stringify(key)).join(' | ');
const declarations=read('../plugin/index.d.ts');
const types=declarations.slice(0,declarations.indexOf('export type FileMetadata'))+
  declarations.slice(declarations.indexOf('export type Dataset ='))
    .replace('op:string;value','op:"eq"|"ne"|"gt"|"gte"|"lt"|"lte"|"contains";value')
    .replace('totals:DatasetRow|null','totals:Metrics|null')
    .replace('metrics:DatasetRow','metrics:Metrics')
    .replace('calendar:unknown','calendar:CalendarRules|null')+
  'export type ReeflatErrorCode = '+union(codes)+';\n'+read('plugin.d.ts');
const functions=new Map();
for(const file of ['index.js','conflict.js']){
  for(const match of read('../plugin/'+file).matchAll(/^export (?:async )?function (\w+)\([^\n]*(?:\n(?:[ \t].*\n)*\})?/gm)){
    functions.set(match[1],match[0]);
  }
}
functions.set('openCollection',read('../plugin/index.js').match(/^export const openCollection = [\s\S]*?^}, newId\);/m)[0]);
const methods=name=>[...(functions.get(name)||'').matchAll(/globalThis\.reeflat\.(\w+)/g)].map(m=>m[1]);
const source=read('../plugin/collection.js').replace(/^import .*;\n/,'').replace('export function','function')+
  '\nconst errorCodes = new Set('+JSON.stringify(codes)+');\n'+
  'export function isReeflatError(value) { return value !== null && typeof value === "object" && errorCodes.has(value.code); }\n'+
  'export function readPackageResource(key,offset=0,length=8192) { return globalThis.reeflat.readPackageResource(key,offset,length); }\n'+
  names.map(name=>{
    assert(functions.has(name),name);
    for(const method of methods(name))assert(new RegExp('^    '+method+'(?:\\(|[:,])','m').test(runner),method);
    return functions.get(name);
  }).join('\n')+'\n';
const expected=[...names,'readPackageResource','isReeflatError'].sort();
assert.deepEqual([...new Set([...types.matchAll(/^export function (\w+)/gm)].map(m=>m[1]))].sort(),expected);
assert(!/assets-client|resource-client|syncDependencies|keepAlive|accountId|openProgram|selectPrograms|listDesktopItems|listApplications|selectResourceDirectory/.test(source+types));
const tokens=Object.fromEntries(Object.keys(light).map(key=>['--rf-'+key,{light:light[key],dark:dark[key]}]));
assert.equal(Object.keys(tokens).length,416);
assert.equal(Object.keys(dark).length,416);
for(const kind of ['plugin','theme']){
  const folder=join(destination,kind);
  mkdirSync(folder);
  const write=(name,body)=>writeFileSync(join(folder,name),body,{flag:'wx'});
  const files=['index.js','index.d.ts','cli.mjs','README.md'];
  const sample=new URL(kind+'/',import.meta.url);
  if(existsSync(sample)){
    cpSync(sample,join(folder,'sample'),{recursive:true});
    files.push('sample');
  }
  write('package.json',JSON.stringify({
    name:'@reeflat/'+kind,version:'0.0.1',license:'AGPL-3.0-only',type:'module',engines:{node:'>=22.18'},
    files,bin:{['reeflat-'+kind]:'./cli.mjs'},types:'./index.d.ts',
    exports:{'.':{types:'./index.d.ts',import:'./index.js'}}
  },null,2)+'\n');
  write('cli.mjs',read('cli.mjs'));
  write('README.md',read(kind+'.md'));
  write('index.js',kind==='plugin'?source:
    'export const tokens = '+JSON.stringify(tokens,null,2)+';\nexport const icons = '+JSON.stringify(iconNames)+';\n');
  write('index.d.ts',kind==='plugin'?types:
    'export type ThemeToken = '+union(Object.keys(tokens))+';\nexport type IconName = '+union(iconNames)+';\n'+
    'export const tokens: Readonly<Record<ThemeToken,Readonly<{light:string;dark:string}>>>;\nexport const icons: readonly IconName[];\n');
  const sdk=await import(pathToFileURL(join(folder,'index.js')));
  if(kind==='theme'){
    assert.deepEqual(sdk.tokens,tokens);
    assert.deepEqual(sdk.icons,iconNames);
  }else{
    assert.deepEqual(Object.keys(sdk).sort(),expected);
    for(const code of codes)assert(sdk.isReeflatError({code}));
    assert(!sdk.isReeflatError({code:'other'}));
  }
}
const ledger=Object.entries(groups).flatMap(([visibility,areas])=>Object.entries(areas).flatMap(([area,symbols])=>symbols.map(name=>({
  name,visibility,area,kind:typeof internal[name],runner:methods(name),
  signature:types.split('\n').filter(line=>line.startsWith('export function '+name+'(')||line.startsWith('export function '+name+'<'))
}))));
writeFileSync(join(destination,'ledger.json'),JSON.stringify({symbols:ledger,codes,exports:expected,tokens:Object.keys(tokens).length,icons:iconNames.length},null,2));
console.log('Checked',ledger.length,'symbols,',expected.length,'public exports and',codes.length,'error codes');
