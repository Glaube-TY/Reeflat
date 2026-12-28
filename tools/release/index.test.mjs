import {test} from "node:test";
import assert from "node:assert/strict";
import {createHash} from "node:crypto";
import {mkdtempSync,readFileSync,rmSync,writeFileSync} from "node:fs";
import {tmpdir} from "node:os";
import {join} from "node:path";
import {canonical,generate,delegate,issue,verifyEnvelope,plan} from "./index.mjs";

test("offline release signing, expiry and conditional two-version retention",async t=>{
 const dir=mkdtempSync(join(tmpdir(),"release-"));
 t.after(()=>rmSync(dir,{recursive:true,force:true}));
 const key=name=>join(dir,name);
 generate(key("root"));
 generate(key("leaf"));
 const root=readFileSync(key("root.pub"),"utf8");
 const now=Date.now();
 const authority=delegate(readFileSync(key("root")),readFileSync(key("leaf.pub"),"utf8"),"leaf",1,now,now+60000);
 const history=[];
 for(let sequence=1;sequence<=3;sequence++){
  const version="0.0."+sequence;
  for(const suffix of ["x64-setup.exe","x64-portable.zip","arm64-v8a.apk"])writeFileSync(key("Reeflat_"+version+"_"+suffix),suffix);
  history.unshift(await issue(dir,{version,sequence,versionCode:sequence,commit:"a".repeat(40),sourceDirty:false,notes:"更新",expiresAt:now+30000},authority,readFileSync(key("leaf")),root));
 }
 const [candidate,latest,old]=history;
 assert.throws(()=>verifyEnvelope({...candidate,notes:"tamper"},root));
 assert.throws(()=>verifyEnvelope(candidate,root,now+31000));
 assert.throws(()=>verifyEnvelope(candidate,authority.publicKey));
 const paths=Object.values(old.assets).map(row=>"releases/"+old.version+"/"+row.sha256+"/"+row.filename);
 const input={bucket:"reeflat-releases",history:{stable:[latest,old],preview:[]},objects:Object.fromEntries(paths.map(path=>[path,'"tag"'])),heads:{preview:null,stable:{etag:'"live"',sha256:createHash("sha256").update(canonical(latest)).digest("hex")}}};
 const result=plan(input,candidate,root);
 assert.equal(result.dryRun,true);
 assert.deepEqual(result.cleanup.map(row=>row.path),paths);
 assert.equal(result.head.ifMatch,'"live"');
 assert.ok(result.uploads.every(row=>row.ifNoneMatch==="*"));
 assert.throws(()=>plan({...input,bucket:"other"},candidate,root));
 assert.throws(()=>plan(input,latest,root));
 input.objects[paths[0]]='W/"old"';
 assert.throws(()=>plan(input,candidate,root));
});
