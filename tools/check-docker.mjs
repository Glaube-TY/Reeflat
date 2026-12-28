import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { parse } from 'yaml'

const load = path => parse(readFileSync(path, 'utf8'), { merge: true })
const workflow = load('.github/workflows/publish-docker.yml')
const { build, publish } = workflow.jobs
assert.deepEqual(Object.keys(workflow.on), ['workflow_dispatch'])
assert.deepEqual(Object.keys(workflow.jobs), ['build', 'publish'])
assert.equal(workflow.on.workflow_dispatch.inputs.dry_run.default, true)
assert.equal(workflow.on.workflow_dispatch.inputs.dry_run.type, 'boolean')
assert.deepEqual(workflow.permissions, { contents: 'read' })
assert.equal(build.permissions, undefined)
assert.deepEqual(publish.permissions, { packages: 'write' })
assert.equal(publish.environment, 'release-publish')
assert.equal(publish.needs, 'build')
assert.equal(publish.if, "inputs.dry_run == false && github.repository == 'Glaube-TY/Reeflat' && github.ref == 'refs/heads/main'")
for (const job of [build, publish]) {
  for (const step of job.steps) {
    if (step.uses) assert.match(step.uses, /^actions\/[\w-]+@[a-f0-9]{40}$/)
    assert.doesNotMatch(step.run ?? '', /set -\w*x|\$\{\{|--password\s|\benv\s*$|printenv/m)
  }
}
assert.doesNotMatch(JSON.stringify(build), /secrets\.|github\.token|--push|packages: write|docker login|docker push/)
assert.equal(build.steps.find(step => step.uses?.startsWith('actions/upload-artifact@')).if, "inputs.dry_run == false && github.ref == 'refs/heads/main'")
const compile = build.steps.map(step => step.run).join('\n')
assert.equal(compile.match(/docker buildx build/g)?.length, 1)
for (const flag of ['--platform linux/amd64', '--target workbench', '--provenance=mode=max', '--healthcheck', 'compose run --rm --no-deps init']) assert.ok(compile.includes(flag))
const release = publish.steps.at(-1)
assert.deepEqual(Object.keys(release.env).sort(), ['ACR_PASSWORD', 'ACR_REGISTRY', 'ACR_USERNAME', 'EXPECTED', 'GH_TOKEN'])
assert.equal(release.run.match(/--password-stdin/g)?.length, 2)
for (const flag of ['--all --preserve-digests', 'skopeo inspect --raw "$target"', 'publish ghcr.io/glaube-ty/reeflat', 'publish "$ACR_REGISTRY/reeflat/reeflat"']) assert.ok(release.run.includes(flag))
const { init, workbench } = load('deploy/docker-compose.yml').services
assert.equal(init.image, workbench.image)
assert.equal(init.restart, 'no')
assert.deepEqual(init.command, ['--workbench', '--init'])
assert.equal(workbench.depends_on.init.condition, 'service_completed_successfully')
assert.deepEqual(workbench.healthcheck.test, ['CMD', '/reeflat-server', '--healthcheck'])
for (const secret of ['volume', 'token', 'password']) {
  const mount = workbench.volumes.find(item => item.target === '/run/secrets/' + secret)
  assert.ok(mount.read_only && mount.bind.create_host_path === false)
}
console.log('Docker build, smoke, digest promotion, permissions and Compose contract verified')
