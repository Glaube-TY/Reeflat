import { build } from 'esbuild';
import { createHash } from 'node:crypto';
import { mkdir, readFile, writeFile } from 'node:fs/promises';

await mkdir('dist', { recursive: true });
await build({
  entryPoints: ['worker.mjs'], outfile: 'dist/provider.cjs', bundle: true,
  platform: 'node', format: 'cjs', target: 'node22',
});
const bytes = await readFile('dist/provider.cjs');
await writeFile('dist/resources.json', JSON.stringify({
  'provider.cjs': createHash('sha256').update(bytes).digest('hex'),
}));
