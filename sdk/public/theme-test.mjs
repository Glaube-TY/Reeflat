import {readFileSync} from 'node:fs';
import {stripTypeScriptTypes} from 'node:module';
import assert from 'node:assert/strict';
import {light,iconNames} from '../../tools/theme.mjs';

const source=readFileSync(new URL('../../apps/ui/theme-resources.ts',import.meta.url),'utf8');
const body=stripTypeScriptTypes(source.replace(/^import .*$/gm,'')).replace(/^export /gm,'');
const installedTheme=Function('light','icons',body+'\nreturn installedTheme;')(light,Object.fromEntries(iconNames.map(key=>[key,true])));
const snapshots=readFileSync(process.argv[2],'utf8').split(/\r?\n/).filter(line=>line.startsWith('THEME '));
assert.equal(snapshots.length,2);
for(const snapshot of snapshots){
  const {row,resources}=JSON.parse(snapshot.slice(6));
  const theme=installedTheme(row,async(operation,input)=>{
    assert.equal(operation,'platform.plugins.resources.read');
    assert.equal(input.installationRevision,row.revision);
    return {ok:true,result:resources[input.path]};
  });
  for(const mode of ['light','dark']){
    const {style,icons}=await theme.load(mode,mode);
    assert.equal(style.accent,mode==='light'?'#176b62':'#8addce');
    assert.equal(icons['reeflat-add'].url,'data:image/svg+xml;base64,'+resources['add.svg'].base64);
    console.log(JSON.stringify({version:row.version,mode,style,icons:Object.keys(icons)}));
  }
}
