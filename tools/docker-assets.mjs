import { createHash } from 'node:crypto'
import { lstatSync, readdirSync, readFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'

const output = 'apps/ui/dist/web'
const root = join(output, 'Reeflat')
const files = new Map()
for (const relative of readdirSync(root, { recursive: true }).sort()) {
  const path = join(root, relative)
  const info = lstatSync(path)
  if (info.isDirectory()) continue
  if (!info.isFile() || !info.size) throw new Error(relative)
  files.set(relative.replaceAll('\\', '/'), createHash('sha256').update(readFileSync(path)).digest('hex'))
}
for (const required of [/^index\.html$/, /^app\.\w+\.js$/, /^nsh\.\w+\.wasm$/, /^nsh-start\.\w+\.js$/, /^assets\//]) {
  if (![...files.keys()].some(name => required.test(name))) throw new Error(String(required))
}
writeFileSync(join(output, 'inventory.json'), JSON.stringify(Object.fromEntries(files)))
console.log(files.size, 'web files')
