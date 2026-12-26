// Builds the native module for this machine and puts it next to index.js.
// `--debug` builds faster; `--target <triple>` cross-compiles, and then
// `--as <platform>-<arch>` names the result.
import { execFileSync } from 'node:child_process'
import { copyFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { parseArgs } from 'node:util'

const { values } = parseArgs({
  options: { debug: { type: 'boolean' }, target: { type: 'string' }, as: { type: 'string' } }
})
const here = dirname(fileURLToPath(import.meta.url))
const name = values.as ?? `${process.platform}-${process.arch}`
const args = ['build', '--package', 'agent-changeset-node', '--locked', '--message-format=json-render-diagnostics']
if (!values.debug) args.push('--release')
if (values.target) args.push('--target', values.target)
const output = execFileSync('cargo', args, {
  cwd: here,
  encoding: 'utf8',
  maxBuffer: 1 << 28,
  stdio: ['ignore', 'pipe', 'inherit']
})
const library = output
  .split('\n')
  .filter(Boolean)
  .map((line) => JSON.parse(line))
  .filter((message) => message.reason === 'compiler-artifact' && message.target.name === 'agent_changeset_node')
  .flatMap((message) => message.filenames)
  .find((file) => /\.(so|dylib|dll)$/.test(file))
if (!library) throw new Error('cargo did not report a library')
const result = join(here, `agent-changeset.${name}.node`)
copyFileSync(library, result)
console.log(result)
