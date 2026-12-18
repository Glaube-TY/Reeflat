#!/usr/bin/env node
import { createHash } from 'node:crypto';
import { lstat, readdir, readFile, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { packageZip } from './zip.mjs';
import {checkDisplay} from './display.mjs';
import { manifestDirectory, readPluginManifest } from './manifest.mjs';

// Author-side tool only. The host independently validates every field and byte.
export async function pack(directory, output, {market=false}={}) {
  const root = path.resolve(directory), target = path.resolve(output);
  const relative = path.relative(root, target);
  if (!relative.startsWith('..' + path.sep) && !path.isAbsolute(relative)) {
    throw new Error('Package output must be outside the input directory');
  }
  if ((await lstat(root)).isSymbolicLink()) throw new Error('Links are not package files');
  const manifest = await readPluginManifest(root);
  if (!target.toLowerCase().endsWith('.zip')) throw Error('Expected a .zip output');
  if (Object.hasOwn(manifest, 'appearance')) throw Error('Expected a plugin');
  if (manifest.views.some(view => view.kind !== 'web')) throw new Error('Third-party views must use web resources');
  const files = Object.create(null), metadata = Object.create(null);
  let size = 0, entries = 0;
  async function visit(relative) {
    if (relative === 'plugin.json' || relative === manifestDirectory) return;
    if (++entries > 256) throw new Error('Package entry limit');
    const absolute = path.join(root, relative);
    const stat = await lstat(absolute);
    if (stat.isSymbolicLink()) throw new Error('Links are not package files');
    if (stat.isDirectory()) {
      for (const name of (await readdir(absolute)).sort()) await visit(path.join(relative, name));
    } else if (stat.isFile()) {
      const name = relative.split(path.sep).join('/');
      size += stat.size;
      if (size > 4 * 1024 * 1024 || Object.keys(files).length >= 128) {
        throw new Error('Package size limit');
      }
      const bytes = await readFile(absolute);
      files[name] = bytes;
      metadata[name] = { size: bytes.length, sha256: createHash('sha256').update(bytes).digest('hex') };
    } else { throw new Error('Not a regular package file'); }
  }
  await visit('');
  if (!Object.keys(files).length || (manifest.runtime === 'ecmascript' ? !Object.hasOwn(files, manifest.entry) : manifest.entry !== null)) {
    throw new Error('Missing resources or invalid plugin entry');
  }
  checkDisplay(manifest, files, market);
  const encoded = packageZip({ ...manifest, files: metadata }, files);
  await writeFile(target, encoded, { flag: 'wx' });
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  if (process.argv.length !== 4) throw new Error('Usage: reefpack <built-directory> <package.zip>');
  await pack(process.argv[2], process.argv[3]);
}
