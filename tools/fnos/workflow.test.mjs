import {strict as assert} from 'node:assert'
import {createRequire} from 'node:module'
import {readFileSync} from 'node:fs'
import test from 'node:test'

const {parse} = createRequire(new URL('../services/package.json', import.meta.url))('yaml')
const source = readFileSync(new URL('../../.github/workflows/check-fnos.yml', import.meta.url), 'utf8')
const workflow = parse(source)

test('manual verification only, no write permissions or credential forwarding', () => {
  assert.deepEqual(workflow.on, {workflow_dispatch: null})
  assert.deepEqual(workflow.permissions, {contents: 'read'})
  assert.deepEqual(Object.keys(workflow.jobs), ['check'])
  const job = workflow.jobs.check
  assert.deepEqual(Object.keys(job).sort(), ['runs-on', 'steps', 'timeout-minutes'])
  assert.equal(job['runs-on'], 'ubuntu-24.04')
  const [checkout, node, build] = job.steps
  assert.equal(job.steps.length, 3)
  assert.match(checkout.uses, /^actions\/checkout@[a-f0-9]{40}$/)
  assert.deepEqual(checkout.with, {'persist-credentials': false})
  assert.match(node.uses, /^actions\/setup-node@[a-f0-9]{40}$/)
  assert.doesNotMatch(source, /\$\{\{|\b(?:secrets?|token|publish|upload|push|write|release-action|environment)\b/i)
  assert.match(build.run, /sha256sum -c -[\s\S]*cargo build --locked --release --target x86_64-unknown-linux-musl -p reeflat-server/)
  const lines = build.run.split('\n').filter(line => line.startsWith('python3 -B tools/fnos/package.py'))
  assert.deepEqual(lines, ['python3 -B tools/fnos/package.py "${inputs[@]}"', 'python3 -B tools/fnos/package.py "${inputs[@]}" --verify'])
  assert.match(build.run, /inputs=\(--app reeflatdev /)
  const verifier = readFileSync(new URL('package.py', import.meta.url), 'utf8')
  assert.ok(build.run.includes(verifier.match(/LINUX_PIN = "([0-9a-f]{64})"/)[1] + '  fnpack'))
})
