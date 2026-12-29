import {readFileSync} from 'node:fs';
import {stripTypeScriptTypes} from 'node:module';
import assert from 'node:assert/strict';
import {light,iconNames} from '../../tools/theme.mjs';

const source=readFileSync(new URL('../../apps/ui/theme-resources.ts',import.meta.url),'utf8');
const body=stripTypeScriptTypes(source.replace(/^import .*$/gm,'')).replace(/^export /gm,'');
const signal=initial=>{
  let value=initial;
  return Object.assign(()=>value,{set:next=>{value=next;}});
};
const installedTheme=Function('light','icons','signal',body+'\nreturn installedTheme;')(light,Object.fromEntries(iconNames.map(key=>[key,true])),signal);
const snapshots=readFileSync(process.argv[2],'utf8').split(/\r?\n/).filter(line=>line.startsWith('THEME '));
assert.equal(snapshots.length,2);
for(const snapshot of snapshots){
  const {row,resources}=JSON.parse(snapshot.slice(6));
  let iconReads=0;
  const theme=installedTheme(row,async(operation,input)=>{
    assert.equal(operation,'platform.plugins.resources.read');
    assert.equal(input.installationRevision,row.revision);
    const {path,offset,length}=input;
    const resource=resources[path];
    const bytes=Buffer.from(resource.base64,'base64');
    assert.equal(bytes.length,resource.totalBytes);
    if(path==='add.svg'&&length>0)iconReads++;
    return {ok:true,result:{...resource,base64:bytes.subarray(offset,offset+length).toString('base64')}};
  });
  for(const mode of ['light','dark']){
    const before=iconReads;
    const {style,icons}=await theme.load(mode,mode);
    assert.equal(style.accent,mode==='light'?'#176b62':'#8addce');
    assert.equal(iconReads,before);
    assert.equal(icons['reeflat-add'],undefined);
    await new Promise(resolve=>setImmediate(resolve));
    const icon=icons['reeflat-add'];
    assert.equal(icon.url,'data:image/svg+xml;base64,'+resources['add.svg'].base64);
    assert.equal(icons['reeflat-add'],icon);
    assert.equal(iconReads,before+1);
    console.log(JSON.stringify({version:row.version,mode,style,icons:Object.keys(icons)}));
  }
}
