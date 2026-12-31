import { createHash } from 'node:crypto'
import { lstatSync, readdirSync, readFileSync, writeFileSync } from 'node:fs'
import { basename, join } from 'node:path'
import { checkNshAsset } from './nsh.mjs'

const output = 'apps/ui/dist/web'
const root = join(output, 'Reeflat')
const files = new Map()
for (const relative of readdirSync(root, { recursive: true }).sort()) {
  const path = join(root, relative)
  const info = lstatSync(path)
  if (info.isDirectory()) continue
  checkNshAsset(basename(relative))
  if (!info.isFile() || !info.size) throw new Error(relative)
  files.set(relative.replaceAll('\\', '/'), createHash('sha256').update(readFileSync(path)).digest('hex'))
}
const names = [...files.keys()]
if (!names.some(name => name.startsWith('assets/'))) throw new Error('Missing assets')
for (const required of [/^index\.html$/, /^app\.\w+\.js$/, /^nsh\.\w+\.wasm$/, /^nsh-start\.\w+\.js$/]) {
  const matches = names.filter(name => required.test(name))
  if (matches.length !== 1) throw new Error(String(required))
  const [name] = matches
  if (name.endsWith('.wasm') && name !== `nsh.${files.get(name).slice(0, 10)}.wasm`) throw new Error(name)
}
writeFileSync(join(output, 'inventory.json'), JSON.stringify(Object.fromEntries(files)))
console.log(files.size, 'web files')
