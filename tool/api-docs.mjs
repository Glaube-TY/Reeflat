import {readFile} from 'node:fs/promises';
import {fileURLToPath} from 'node:url';
import {build} from 'vite';
import {scopedHostMessages} from './i18n-build.mjs';
const root=new URL('../',import.meta.url);
export async function readAPIDocs(){
 const files=new Map();
 files.set('index.html',await readFile(new URL('apps/desktop/src/api-docs/index.html',root)));
 const bootstrap=await build({configFile:false,root:fileURLToPath(root),logLevel:'silent',plugins:[scopedHostMessages('apiDocs')],build:{
  write:false,lib:{entry:fileURLToPath(new URL('apps/desktop/src/api-docs/bootstrap.js',root)),name:'ReeflatAPIDocs',formats:['iife']},minify:true,sourcemap:false,
 }});
 const entry=(Array.isArray(bootstrap)?bootstrap[0]:bootstrap).output.find(item=>item.type==='chunk'&&item.isEntry);
 if(!entry)throw Error('Missing API documentation bundle');
 files.set('bootstrap.js',entry.code);
 for(const name of ['swagger-ui.css','swagger-ui-bundle.js'])files.set(name,await readFile(new URL('node_modules/swagger-ui-dist/'+name,root)));
 let notices='';
 for(const name of ['swagger-ui-dist']){
  const base=new URL('node_modules/'+name+'/',root),pkg=JSON.parse(await readFile(new URL('package.json',base),'utf8'));
  notices+=name+' '+pkg.version+'\n'+await readFile(new URL('LICENSE',base),'utf8')+'\n\n';
 }
 for(const name of ['NOTICE','swagger-ui-bundle.js.LICENSE.txt'])notices+='swagger-ui-dist/'+name+'\n'+await readFile(new URL('node_modules/swagger-ui-dist/'+name,root),'utf8')+'\n\n';
 files.set('THIRD_PARTY_NOTICES.txt',notices);
 return files;
}
