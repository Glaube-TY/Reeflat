import {createHash} from 'node:crypto';
import {gunzipSync,gzipSync} from 'node:zlib';
import {build} from 'vite';
import {copyFile, mkdir, readFile, rm, writeFile} from 'node:fs/promises';
import {join, resolve} from 'node:path';
import {fileURLToPath, pathToFileURL} from 'node:url';
import {readPluginManifest} from '../../sdk/plugin/manifest.mjs';
import settings from './package.json' with {type:'json'};

const root=fileURLToPath(new URL('../../',import.meta.url));
const dependencies=Object.fromEntries(['markdown-it','yaml','node-diff3'].map(name=>[name,fileURLToPath(import.meta.resolve(name))]));

export async function buildService(key,{sdk=join(root,'sdk/plugin/index.js'),output}) {
  if(process.versions.node!==settings.engines.node)throw Error('Expected Node '+settings.engines.node);
  const source=join(root,'plugins',key);
  const alias={...dependencies,'@reeflat/plugin':resolve(sdk),'@reeflat/contracts':join(root,'packages/contracts/src/index.ts')};
  const result=await build({configFile:false,envFile:false,root:source,logLevel:'silent',resolve:{alias},
    build:{write:false,lib:{entry:join(source,'src/main.js'),name:'ReeflatBuiltin',formats:['iife'],fileName:()=> 'main.js'},
      target:'es2020',minify:true,sourcemap:false}});
  const files=(Array.isArray(result)?result[0]:result).output;
  const [entry]=files;
  if(files.length!==1||entry.type!=='chunk'||entry.fileName!=='main.js'||entry.imports.length||entry.dynamicImports.length)throw Error('Expected one standalone service');
  const external=Object.entries(entry.modules).filter(([,info])=>info.renderedLength>0).map(([id])=>id.replaceAll('\\','/').split('/node_modules/').at(1)).filter(Boolean);
  const notices=key==='notes'||key==='tasks';
  if(external.length&&!notices)throw Error('Missing notices for '+key);
  console.log(JSON.stringify({key,dependencies:[...new Set(external.map(id=>id.split('/')[0]))].sort()}));
  await mkdir(output,{recursive:true});
  await writeFile(join(output,'main.js'),entry.code);
  const notice='THIRD_PARTY_NOTICES.txt';
  if(notices)await copyFile(join(source,notice),join(output,notice));
  else await rm(join(output,notice),{force:true});
}

function compile(module,source){
  const deny=()=>{throw Error('Unexpected compiler import')};
  function clock_time_get(id,precision,address){
    new DataView(vm.memory.buffer).setBigUint64(address,0n,true);
    return 0;
  }
  const wasi=new Proxy({clock_time_get,proc_exit:deny},{get:(table,key)=>table[key]??(()=>76)});
  const vm=new WebAssembly.Instance(module,{env:{jsFunctionProxy:deny},wasi_snapshot_preview1:wasi}).exports;
  function allocate(length){
    const address=vm.malloc(length);
    if(address<=0)throw Error('QuickJS allocation failed');
    return address;
  }
  function put(text){
    const bytes=Buffer.from(text+'\0');
    const address=allocate(bytes.length);
    new Uint8Array(vm.memory.buffer,address,bytes.length).set(bytes);
    return address;
  }
  const runtime=vm.New_QJS(16<<20,256<<10,0,8<<20);
  if(!runtime)throw Error('QuickJS startup failed');
  const context=vm.QJS_GetContext(runtime);
  const options=vm.QJS_CreateEvalOption(put(source+'\n;true'),0,0,put('plugin.js'),8);
  if(!context||!options)throw Error('QuickJS setup failed');
  const length=allocate(4);
  const code=vm.QJS_Compile(context,options,length);
  if(!code||vm.JS_HasException(context))throw Error('QuickJS compilation failed');
  const size=new DataView(vm.memory.buffer).getUint32(length,true);
  if(size<1||size>2<<20||vm.memory.buffer.byteLength>32<<20)throw Error('QuickJS compiler limit');
  return gzipSync(new Uint8Array(vm.memory.buffer,code,size),{level:9});
}

if(process.argv[1]&&import.meta.url===pathToFileURL(process.argv[1]).href){
  const wasm=await readFile(join(root,'crates/reeflat-runner/quickjs.wasm.gz'));
  const compiler=new WebAssembly.Module(gunzipSync(wasm));
  const sha256=bytes=>createHash('sha256').update(bytes).digest();
  for(const key of ['notes','tasks','accounting','calendar','capsules','journal','files','launcher','assistant']){
    const output=join(process.argv[2],key);
    const manifest=await readPluginManifest(join(root,'plugins',key));
    if(manifest.key!==key||manifest.minAppVersion!=='0.0.1')throw Error('Incompatible service');
    await buildService(key,{output});
    await copyFile(join(root,'plugins',key,'assets/app-icon.webp'),join(output,'app-icon.webp'));
    const source=await readFile(join(output,'main.js'),'utf8');
    const image=compile(compiler,source);
    await writeFile(join(output,'main.qbc'),Buffer.concat([sha256(wasm),sha256(source),image]));
    await writeFile(join(output,'plugin.json'),JSON.stringify({...manifest,version:'0.0.0'}));
  }
}
