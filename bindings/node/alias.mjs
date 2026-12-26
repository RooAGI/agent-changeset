// Writes the npm package `agent-changeset` to the folder `alias`: the short name
// of @rooagi/agent-changeset. It holds no code of its own, only the dependency.
import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const here = dirname(fileURLToPath(import.meta.url))
const { name, version, description, license, repository, engines } = JSON.parse(
  readFileSync(join(here, 'package.json'), 'utf8')
)
const out = join(here, 'alias')
mkdirSync(out, { recursive: true })
const manifest = {
  name: 'agent-changeset',
  version,
  description,
  license,
  repository,
  type: 'module',
  main: 'index.js',
  types: 'index.d.ts',
  files: ['index.js', 'index.d.ts', 'LICENSE', 'NOTICE'],
  engines,
  dependencies: { [name]: version }
}
writeFileSync(join(out, 'package.json'), `${JSON.stringify(manifest, null, 2)}\n`)
for (const file of ['index.js', 'index.d.ts']) writeFileSync(join(out, file), `export * from '${name}'\n`)
for (const file of ['LICENSE', 'NOTICE']) copyFileSync(join(here, file), join(out, file))
const readme = readFileSync(join(here, 'README.md'), 'utf8')
writeFileSync(
  join(out, 'README.md'),
  readme.replaceAll(name, 'agent-changeset').replace('\n\n', `\n\nThis is the short name of [\`${name}\`](https://www.npmjs.com/package/${name}). Both are the same.\n\n`)
)
