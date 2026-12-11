import {build} from 'vite';
import {mkdir,copyFile,writeFile} from 'node:fs/promises';
import path from 'node:path';
import {fileURLToPath,pathToFileURL} from 'node:url';
import {readPluginManifest} from '../../sdk/plugin/manifest.mjs';
const source=fileURLToPath(new URL('.',import.meta.url));

export async function buildPlugin({sdk,output}){
 const result=await build({configFile:false,root:source,logLevel:'silent',resolve:{alias:{'@reeflat/plugin':sdk}},build:{write:false,lib:{entry:path.join(source,'src/main.js'),name:'ReeflatTasks',formats:['iife'],fileName:()=> 'main.js'},target:'es2020',minify:false,sourcemap:false}});
 const files=Array.isArray(result)?result[0].output:result.output,entry=files.find(file=>file.fileName==='main.js');
 if(files.length!==1||entry?.type!=='chunk')throw Error('Unexpected Tasks build output');
 await writeFile(path.join(output,'main.js'),entry.code);
 await copyFile(path.join(source,'THIRD_PARTY_NOTICES.txt'),path.join(output,'THIRD_PARTY_NOTICES.txt'));
}
if(process.argv[1]&&import.meta.url===pathToFileURL(process.argv[1]).href){
 if(process.argv.length!==4)throw Error('Usage: node build.mjs <public-sdk-path> <new-output-directory>');
 const [sdk,output]=process.argv.slice(2);await mkdir(output);await writeFile(path.join(output,'plugin.json'),JSON.stringify(await readPluginManifest(source)));await buildPlugin({sdk,output});
}
