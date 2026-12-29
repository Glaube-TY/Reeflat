import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { parse } from 'yaml'

const load = path => parse(readFileSync(path, 'utf8'), { merge: true })
const workflow = load('.github/workflows/publish-docker.yml')
const { build, publish } = workflow.jobs
assert.deepEqual(Object.keys(workflow.on), ['workflow_dispatch'])
assert.deepEqual(Object.keys(workflow.jobs), ['build', 'publish'])
const { mode } = workflow.on.workflow_dispatch.inputs
assert.equal(mode.type, 'choice')
assert.equal(mode.default, 'dry_run')
assert.deepEqual(mode.options, ['dry_run', 'drill', 'release'])
const allowed = "(inputs.mode == 'drill' || inputs.mode == 'release') && github.repository == 'Glaube-TY/Reeflat' && github.ref == 'refs/heads/main'"
assert.deepEqual(workflow.permissions, { contents: 'read' })
assert.equal(build.permissions, undefined)
assert.deepEqual(publish.permissions, { packages: 'write' })
assert.equal(publish.environment, 'release-publish')
assert.equal(publish.needs, 'build')
assert.equal(publish.if, allowed)
for (const job of [build, publish]) {
  for (const step of job.steps) {
    if (step.uses) assert.match(step.uses, /^actions\/[\w-]+@[a-f0-9]{40}$/)
    assert.doesNotMatch(step.run ?? '', /set -\w*x|\$\{\{|--password\s|\benv\s*$|printenv/m)
  }
}
assert.doesNotMatch(JSON.stringify(build), /secrets\.|github\.token|--push|packages: write|docker login|docker push/)
assert.equal(build.steps.find(step => step.uses?.startsWith('actions/upload-artifact@')).if, allowed)
const compile = build.steps.map(step => step.run).join('\n')
assert.equal(compile.match(/docker buildx build/g)?.length, 1)
for (const flag of ['--platform linux/amd64', '--target workbench', '--provenance=mode=max', '--healthcheck', 'compose run --rm --no-deps init']) assert.ok(compile.includes(flag))
assert.ok(compile.includes('--output "type=oci,oci-artifact=false,dest=$archive"'))
const release = publish.steps.at(-1)
assert.deepEqual(Object.keys(release.env).sort(), ['ACR_PASSWORD', 'ACR_REGISTRY', 'ACR_USERNAME', 'EXPECTED', 'GH_TOKEN', 'MODE'])
assert.equal(release.env.MODE, '${{ inputs.mode }}')
const { version } = load('apps/ui/nsh.json')
assert.match(release.run, /case "\$MODE" in\s+drill\) tag=drill ;;\s+release\) tag=\d+\.\d+\.\d+ ;;\s+\*\) exit 1 ;;\s+esac/)
assert.ok(release.run.includes(`release) tag=${version} ;;`))
assert.ok(release.run.includes('local target="docker://$1:$tag"'))
assert.ok(release.run.includes('"$MODE" == drill ||'))
assert.doesNotMatch(release.run, /:latest|:\d+\.\d+\.\d+|docker push/)
assert.equal(release.run.match(/skopeo copy/g)?.length, 1)
assert.equal(release.run.match(/--password-stdin/g)?.length, 2)
for (const flag of ['--all --preserve-digests', 'skopeo inspect --raw "$target"', 'publish ghcr.io/glaube-ty/reeflat', 'publish "$ACR_REGISTRY/reeflat/reeflat"']) assert.ok(release.run.includes(flag))
const { init, workbench } = load('deploy/docker-compose.yml').services
assert.equal(init.image, workbench.image)
assert.equal(workbench.image, '${REEFLAT_IMAGE:-ghcr.io/glaube-ty/reeflat:' + version + '}')
assert.equal(init.restart, 'no')
assert.deepEqual(init.command, ['--workbench', '--init'])
assert.equal(workbench.depends_on.init.condition, 'service_completed_successfully')
assert.deepEqual(workbench.healthcheck.test, ['CMD', '/reeflat-server', '--healthcheck'])
for (const secret of ['volume', 'token', 'password']) {
  const mount = workbench.volumes.find(item => item.target === '/run/secrets/' + secret)
  assert.ok(mount.read_only && mount.bind.create_host_path === false)
}
console.log('Docker build, smoke, digest promotion, permissions and Compose contract verified')
