import { build } from 'esbuild';
import { copyFile, lstat, mkdir, readdir, writeFile } from 'node:fs/promises';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { readPluginManifest } from '../../../sdk/plugin/manifest.mjs';

const root = dirname(fileURLToPath(import.meta.url));
const output = join(root, 'dist');
await mkdir(output, { recursive: true });
if ((await lstat(output)).isSymbolicLink()) throw new Error('Build output must be a real directory.');
for (const file of await readdir(output, { withFileTypes: true })) {
  if (!file.isFile() || !['plugin.json', 'main.js', 'view.html', 'view.js', 'view.css'].includes(file.name)) {
    throw new Error('Use a clean dist directory containing only this build.');
  }
}
await build({
  entryPoints: [join(root, 'src/main.ts'), join(root, 'src/view.js')], outdir: output,
  bundle: true, format: 'iife', platform: 'neutral', target: 'es2020',
  sourcemap: false, legalComments: 'inline',
});
await copyFile(join(root, 'src/view.html'), join(output, 'view.html'));
await writeFile(join(output, 'plugin.json'), JSON.stringify(await readPluginManifest(root)));
