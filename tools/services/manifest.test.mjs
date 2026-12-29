import assert from 'node:assert/strict';
import {mkdtemp, rmdir, unlink, writeFile} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import test from 'node:test';
import {readPluginManifest} from '../../sdk/plugin/manifest.mjs';

test('desktop views declare logical minima independently of preferred fractions', async t => {
  const root = await mkdtemp(join(tmpdir(), 'view-manifest-'));
  const manifest = join(root, 'plugin.json');
  t.after(async () => {
    await unlink(manifest);
    await rmdir(root);
  });
  const base = await readPluginManifest(join(import.meta.dirname, '../../plugins/welcome'));
  const readView = async overrides => {
    const view = {...base.views[0], preferredWidth: 0.01, preferredHeight: 0.02, ...overrides};
    await writeFile(manifest, JSON.stringify({...base, views: [view]}));
    return (await readPluginManifest(root)).views[0];
  };
  assert.equal((await readView({})).minWidth, undefined);
  assert.equal((await readView({minWidth: 1})).minWidth, 1);
  assert.equal((await readView({minHeight: 16384})).minHeight, 16384);
  for (const key of ['minWidth', 'minHeight']) {
    for (const value of [0, -1, 1.5, 16385, '40', null]) {
      await assert.rejects(readView({[key]: value}), /invalid view/);
    }
  }
  for (const key of ['preferredWidth', 'preferredHeight']) {
    for (const value of [0, -1, 1.5, '0.5', null]) {
      await assert.rejects(readView({[key]: value}), /invalid view/);
    }
  }
});
