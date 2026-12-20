import {buildService} from '../../tools/services/build.mjs';
import {readPluginManifest} from '../../sdk/plugin/manifest.mjs';
import {fileURLToPath,pathToFileURL} from 'node:url';
import {join} from 'node:path';
import {mkdir,writeFile} from 'node:fs/promises';

export const buildPlugin=options=>buildService('tasks',options);
if(process.argv[1]&&import.meta.url===pathToFileURL(process.argv[1]).href){
  if(process.argv.length!==4)throw Error('Expected SDK and output directory');
  const [sdk,output]=process.argv.slice(2);
  await mkdir(output);
  await writeFile(join(output,'plugin.json'),JSON.stringify(await readPluginManifest(fileURLToPath(new URL('.',import.meta.url)))));
  await buildPlugin({sdk,output});
}
