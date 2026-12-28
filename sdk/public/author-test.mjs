import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {join,resolve} from 'node:path';
import {mkdirSync,writeFileSync,readFileSync,renameSync,readdirSync} from 'node:fs';
import {createHash} from 'node:crypto';

const [root,npm,tsc,verifier]=process.argv.slice(2).map(value=>resolve(value));
const author=join(root,'author'),sdk=join(root,'sdk');
mkdirSync(root);
mkdirSync(author);
const read=path=>JSON.parse(readFileSync(path));
const write=(path,value)=>writeFileSync(path,JSON.stringify(value,null,2));
write(join(author,'package.json'),{private:true,type:'module'});
const env={...process.env,REEFLAT_VERIFIER:verifier,npm_config_offline:'true',npm_config_cache:join(root,'cache'),
  npm_config_update_notifier:'false',npm_config_audit:'false',npm_config_fund:'false',npm_config_ignore_scripts:'true',
  npm_config_userconfig:join(root,'empty.npmrc')};
const run=(cwd,...args)=>execFileSync(process.execPath,args,{cwd,env,encoding:'utf8',stdio:['ignore','pipe','inherit']});
run(author,join(import.meta.dirname,'build.mjs'),sdk);
const ledger=read(join(sdk,'ledger.json'));
const tarballs=[];
const results={};
for(const kind of ['plugin','theme']){
  const [packed]=JSON.parse(run(join(sdk,kind),npm,'pack','--offline','--ignore-scripts','--json','--pack-destination',author));
  const sample=kind==='plugin'?['README.md','icon.png','main.js','plugin.json']:['README.md','add.svg','icon.png','plugin.json','theme.css'];
  assert.equal(packed.name,'@reeflat/'+kind);
  assert.equal(packed.version,'0.0.1');
  assert.deepEqual(packed.files.map(f=>f.path).sort(),['README.md','index.js','index.d.ts','cli.mjs','package.json',...sample.map(s=>'sample/'+s)].sort());
  assert.deepEqual(packed.bundled,[]);
  results[kind]={packed};
  tarballs.push(join(author,packed.filename));
}
run(author,npm,'install','--offline','--ignore-scripts','--no-audit','--no-fund',...tarballs);
assert.equal(Object.keys(read(join(author,'package-lock.json')).packages).length,3);
writeFileSync(join(author,'check.mts'),[
  'import * as api from "@reeflat/plugin";',
  'import {tokens,icons,type ThemeToken,type IconName} from "@reeflat/theme";',
  'const token:ThemeToken="--rf-accent", icon:IconName="reeflat-add";',
  'const color:string=tokens[token].dark;',
  'icons.includes(icon);',
  'const methods:Record<keyof typeof api,unknown>={'+ledger.exports.map(name=>name+':api.'+name).join(',')+'};',
  'const errors:Record<api.ReeflatErrorCode,true>={'+ledger.codes.map(code=>code+':true').join(',')+'};',
  'const rows=api.openCollection<{title:string;amount:number}>("items");',
  'api.registerOperation("demo",async()=>{',
  'try {const [row]=(await rows.list({orderBy:"amount"})).items;',
  'const amount:number=row.amount;',
  'const cursor:string|null=(await api.searchRecords("items",{query:row.title})).nextCursor;',
  'const count:number=(await api.aggregateRecords("items",{metrics:[{op:"count",as:"rows"}]})).matched;',
  'return [amount,cursor,count,await api.listRecords("items",{limit:1})];',
  '}catch(error){if(api.isReeflatError(error))return errors[error.code];throw error;}});',
].join('\n'));
run(author,tsc,'--noEmit','--strict','--module','nodenext','--target','es2022','check.mts');
for(const [kind,result] of Object.entries(results)){
  const installed=join(author,'node_modules','@reeflat',kind);
  const manifest=read(join(installed,'package.json'));
  for(const key of ['dependencies','optionalDependencies','peerDependencies','scripts'])assert(!manifest[key]);
  assert.deepEqual(Object.keys(manifest.exports),['.']);
  for(const file of result.packed.files){
    if(file.path.endsWith('.png'))continue;
    const content=readFileSync(join(installed,file.path),'utf8');
    assert(!/assets-client|resource-client|syncDependencies|syncPassword|accountId|keepAlive|openProgram|selectPrograms|listDesktopItems|listApplications|selectResourceDirectory|同步|账号|保活/i.test(content),file.path);
  }
  const cli=join(installed,manifest.bin['reeflat-'+kind]);
  run(author,cli,'init',kind);
  assert.throws(()=>execFileSync(process.execPath,[cli,'init',kind],{cwd:author,env,stdio:'ignore'}));
  const project=join(author,kind);
  const file=join(project,'plugin.json');
  const zip=join(project,'package.zip');
  const previous=join(project,'previous.zip');
  result.check=JSON.parse(run(project,cli,'check'));
  const pack=()=>JSON.parse(run(project,cli,'pack')).packageSha256;
  result.first=pack();
  const bytes=readFileSync(zip);
  result.second=pack();
  assert.deepEqual(readFileSync(zip),bytes);
  assert.equal(result.first,result.second);
  assert.equal(result.first,createHash('sha256').update(bytes).digest('hex'));
  const verify=(...args)=>JSON.parse(execFileSync(verifier,['--market',...args,zip],{cwd:project,encoding:'utf8'}));
  result.verdict=verify();
  assert(result.verdict.ok && result.verdict.kind===kind);
  assert.deepEqual(result.verdict,JSON.parse(run(project,cli,'inspect')));
  assert.equal(result.verdict.display['icon.png'].width,256);
  const input=read(file);
  assert.equal(input.version,'1.0.0');
  renameSync(zip,previous);
  input.version='1.0.1';
  write(file,input);
  pack();
  result.upgrade=verify('--previous',previous);
  assert(result.upgrade.ok && result.upgrade.version==='1.0.1');
  input.author='';
  write(file,input);
  const valid=readFileSync(zip);
  assert.throws(()=>run(project,cli,'pack'),error=>JSON.parse(error.stdout).ok===false);
  assert.deepEqual(readFileSync(zip),valid);
  input.author=result.verdict.author;
  write(file,input);
}
write(join(root,'author.json'),results);
console.log('Strict types, offline packages, deterministic archives and upgrades:',readdirSync(author).filter(f=>f.endsWith('.tgz')));
