import assert from "node:assert/strict";
import {spawnSync} from "node:child_process";
import {mkdirSync,mkdtempSync,readFileSync,rmSync,writeFileSync} from "node:fs";
import {tmpdir} from "node:os";
import {dirname,join} from "node:path";

const workspace=mkdtempSync(join(tmpdir(),"theme-"));
const source="themes/kestrel-web/tokens.css";
const manifest="themes/kestrel-web/plugin.json";
const script="tools/theme.mjs";
const native="apps/desktop/src/theme.rs";
const web="apps/ui/web-host.js";
const config="apps/ui/nsh.json";
const android="apps/android/app/src/main/res/values/reeflat_theme.xml";
const rules="apps/ui/kestrel-rules.json";
const names=[script,source,manifest,native,web,config,android,android.replace("/values/","/values-night/"),rules,"apps/ui/kestrel.ts"];
const read=file=>readFileSync(join(workspace,file),"utf8");
const write=(file,content)=>writeFileSync(join(workspace,file),content);
function run(args,expected=0){
  const result=spawnSync(process.execPath,[script,...args],{cwd:workspace,encoding:"utf8",windowsHide:true});
  assert.equal(result.status,expected,result.stderr);
  return result.stderr;
}
function reject(file,before,after){
  const clean=read(file);
  const changed=clean.replace(before,after);
  assert.notEqual(changed,clean,file+" fixture");
  write(file,changed);
  const error=run(["--check"],1);
  if(file!==source&&file!==manifest)assert(error.includes("Theme drift: "+file),error);
  assert.equal(read(file),changed,"check wrote "+file);
  write(file,clean);
  console.log("Rejected "+file+" ("+before+")");
}
try{
  for(const file of names){
    mkdirSync(dirname(join(workspace,file)),{recursive:true});
    write(file,readFileSync(new URL("../"+file,import.meta.url),"utf8"));
  }
  run([]);
  reject(manifest,'"entry": "tokens.css"','"entry": "theme.css"');
  reject(rules,"#f2f3f5","#ffffff");
  reject(config,"#295ea8","#ffffff");
  reject(native,"0xf5f3f2","0x000000");
  reject(android,'Background">#f2f3f5','Background">#123456');
  reject(web,"--rf-p-light-canvas: #f2f3f5","--rf-p-light-canvas: #ffffff");
  reject(source,"--rf-space: 4px","--rf-space: var(--rf-missing)");
  reject(source,"--rf-space: 4px","--rf-space: var(--rf-space)");
  reject(source,"--rf-space: 4px","--rf-space: calc(1px / 0)");
  reject(source,"--rf-space: 4px","--rf-space: alien(4px)");
  const extended=read(config).replace("{",'{"unmanaged": [ 1, 2 ],');
  write(config,extended.replace("#295ea8","#ffffff"));
  run(["--write"]);
  assert.equal(read(config),extended);
  const once=names.map(read);
  run(["--write"]);
  assert.deepEqual(names.map(read),once);
  run(["--check"]);
  console.log("Unmanaged bytes preserved; deterministic regeneration verified");
}finally{
  rmSync(workspace,{recursive:true,force:true});
}
