import { lstat, mkdir, readFile, readdir, rename, rm, writeFile } from 'node:fs/promises';
import { dirname, join, relative, resolve, sep } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';

const build = resolve(dirname(fileURLToPath(import.meta.url)), '../build');
const cleanup = { recursive: true, force: true, maxRetries: 5, retryDelay: 100 };

async function existing(path) {
  try {
    const item = await lstat(path);
    if (!item.isDirectory()) throw Error('Expected a build directory: ' + path);
    return true;
  } catch (error) {
    if (error.code !== 'ENOENT') throw error;
    return false;
  }
}

async function packageEntries(directory) {
  const entries = await readdir(directory, { recursive: true, withFileTypes: true });
  return entries.map(entry => {
    const name = relative(directory, join(entry.parentPath, entry.name)).split(sep).join('/');
    if (!entry.isFile() && !entry.isDirectory()) throw Error('Unexpected build entry: ' + name);
    return name;
  }).sort();
}

async function verifyPrevious(output, platform) {
  const previous = await packageEntries(output);
  if (!previous.length) return;
  const manifest = JSON.parse(await readFile(join(output, 'manifest.json'), 'utf8'));
  if (manifest.platform !== platform || !Array.isArray(manifest.entries)) {
    throw Error('Unrecognized build manifest: ' + output);
  }
  const owned = new Set(manifest.entries);
  owned.add('manifest.json');
  for (const name of previous) {
    if (owned.has(name)) continue;
    throw Error('Current build contains an unrecognized entry: ' + join(output, name));
  }
}

async function move(source, destination) {
  for (let attempt = 0; ; attempt++) {
    try { await rename(source, destination); return; }
    catch (error) {
      if (process.platform !== 'win32' || !['EPERM', 'EBUSY', 'EACCES'].includes(error.code) || attempt === 5) throw error;
      await delay(100 * (attempt + 1));
    }
  }
}

export async function buildOutput(platform, assemble) {
  if (!['windows-dev', 'windows-release', 'android', 'android-release'].includes(platform)) throw Error('Unknown build platform');
  if (!(await existing(build))) await mkdir(build, { recursive: true });
  const output = join(build, platform), work = join(build, '.work');
  const application = join(work, platform), previous = join(work, 'previous');
  try { await mkdir(work); }
  catch (error) {
    if (error.code === 'EEXIST') throw Error('Build workspace is in use or requires recovery: ' + work, { cause: error });
    throw error;
  }

  try {
    await mkdir(application);
    const manifest = await assemble(application, work);
    const entries = await packageEntries(application);
    await writeFile(join(application, 'manifest.json'), JSON.stringify({ ...manifest, entries }, null, 2) + '\n', { flag: 'wx' });
    const hasPrevious = await existing(output);
    if (hasPrevious) {
      await verifyPrevious(output, platform);
      await move(output, previous);
    }
    try { await move(application, output); }
    catch (error) {
      if (hasPrevious) {
        try { await move(previous, output); }
        catch (rollback) { throw new AggregateError([error, rollback], 'Previous application is preserved at ' + previous); }
      }
      throw error;
    }
    await rm(previous, cleanup);
  } finally {
    if (!(await existing(previous))) await rm(work, cleanup);
  }
}
