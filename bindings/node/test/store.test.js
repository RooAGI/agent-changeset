import assert from 'node:assert/strict'
import { execFileSync, execSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { test } from 'node:test'
import { ChangesetError, Store } from '../index.js'

function fixture(t) {
  const folder = mkdtempSync(join(tmpdir(), 'agent-changeset-'))
  t.after(() => rmSync(folder, { recursive: true, force: true }))
  const project = join(folder, 'project')
  mkdirSync(project)
  writeFileSync(join(project, 'a.txt'), 'one\n')
  return { project, options: { projectRoot: project, dataDir: join(folder, 'data') } }
}

test('merges, lands and undoes', async (t) => {
  const { project, options } = fixture(t)
  const store = await Store.open(options)
  const task = await store.begin('t')
  writeFileSync(join(task.root, 'b.txt'), 'new\n')
  const captured = await task.capture()
  assert.deepEqual(captured.changes, [{ path: 'b.txt', kind: 'added', sensitive: null }])
  const merged = await task.merge()
  assert.equal(merged.outcome, 'clean')
  assert.equal((await task.merged()).token, merged.token)
  assert.equal((await task.land(merged)).outcome, 'landed')
  assert.equal(readFileSync(join(project, 'b.txt'), 'utf8'), 'new\n')
  assert.equal((await task.info()).status, 'landed')
  await assert.rejects(task.land(merged), { name: 'ChangesetError', code: 'stale_merge' })
  assert.equal((await task.undo()).outcome, 'undone')
  assert.ok(!existsSync(join(project, 'b.txt')))
  await task.discard()
  assert.deepEqual(await store.list(), [])
  await assert.rejects(store.get('t'), { code: 'not_found' })
  assert.ok((await store.usage()).storeBytes > 0)
  await store.collectGarbage()
  await store.destroy()
})

test('reports conflicts and what is unresolved', async (t) => {
  const { project, options } = fixture(t)
  const store = await Store.open(options)
  const task = await store.begin('t')
  writeFileSync(join(task.root, 'a.txt'), 'task\n')
  writeFileSync(join(project, 'a.txt'), 'user\n')
  const result = await task.merge()
  assert.equal(result.outcome, 'conflicts')
  assert.equal(result.conflicts[0].markers, true)
  await assert.rejects(task.resolve(['a.txt']), (error) => {
    assert.ok(error instanceof ChangesetError)
    assert.equal(error.code, 'unresolved')
    assert.deepEqual(error.paths, ['a.txt'])
    return true
  })
  writeFileSync(join(task.root, 'a.txt'), 'both\n')
  assert.deepEqual(await task.resolve(['a.txt']), [])
  assert.equal((await task.land(await task.merge())).outcome, 'landed')
  assert.equal(readFileSync(join(project, 'a.txt'), 'utf8'), 'both\n')
})

test('asks for approval of sensitive files', async (t) => {
  const { options } = fixture(t)
  const task = await (await Store.open(options)).begin('t')
  mkdirSync(join(task.root, '.husky'))
  writeFileSync(join(task.root, '.husky/pre-commit'), 'x')
  const merged = await task.merge()
  const asked = await task.land(merged)
  assert.equal(asked.outcome, 'needs_approval')
  assert.equal(asked.changes[0].sensitive, 'hook')
  assert.equal((await task.land(merged, { approved: ['.husky/pre-commit'] })).outcome, 'landed')
})

test('edits the project directly', async (t) => {
  const { project, options } = fixture(t)
  const store = await Store.open(options)
  const expectedSha256 = createHash('sha256').update('one\n').digest('hex')
  const edits = [
    { path: 'a.txt', expectedSha256, content: 'two\n' },
    { path: 'n/b.bin', expectedSha256: null, content: Buffer.from([0, 255]) }
  ]
  assert.equal((await store.apply(edits)).outcome, 'landed')
  assert.deepEqual([...readFileSync(join(project, 'n/b.bin'))], [0, 255])
  const again = await store.apply(edits)
  assert.equal(again.outcome, 'project_changed')
  assert.deepEqual(again.paths, ['a.txt', 'n/b.bin'])
})

test('refuses unknown options', async (t) => {
  const { options } = fixture(t)
  await assert.rejects(Store.open({ ...options, typo: true }), { code: 'invalid_options' })
})

test('says who changed what', async (t) => {
  const { options } = fixture(t)
  const store = await Store.open(options)
  const task = await store.begin('t', { agent: 'writer', labels: { run: '7' } })
  writeFileSync(join(task.root, 'a.txt'), 'two\n')
  await task.land(await task.merge())
  await store.apply([{ path: 'b.txt', expectedSha256: null, content: 'b' }], { agent: 'editor' })
  const [edited, landed] = await store.history()
  assert.equal(edited.actor.agent, 'editor')
  assert.equal(edited.action, 'edited')
  assert.deepEqual(landed.actor, { agent: 'writer', labels: { run: '7' } })
  assert.match(await store.historyDiff(landed.id, 'a.txt'), /^-one\n\+two$/m)
  assert.deepEqual(await store.history({ agent: 'writer', path: 'a.txt' }), [landed])
  await task.undo({ agent: 'person' })
  assert.equal((await store.history({ limit: 1 }))[0].actor.agent, 'person')
  await assert.rejects(store.history({ typo: 1 }), { code: 'invalid_options' })
  await assert.rejects(store.begin('u', { agent: '' }), { code: 'invalid_options' })
})

test('shares folders with the project', async (t) => {
  const { project, options } = fixture(t)
  mkdirSync(join(project, 'node_modules'))
  writeFileSync(join(project, 'node_modules', 'x.js'), 'x\n')
  const store = await Store.open({ ...options, link: ['node_modules', 'web/node_modules'] })
  const task = await store.begin('t')
  assert.equal(readFileSync(join(task.root, 'node_modules', 'x.js'), 'utf8'), 'x\n')
  const { linked, missing } = await task.info()
  assert.deepEqual({ linked, missing }, { linked: ['node_modules'], missing: ['web/node_modules'] })
  const { changes, skipped } = await task.capture()
  assert.deepEqual({ changes, skipped }, { changes: [], skipped: [{ path: 'node_modules', reason: 'linked' }] })
  await task.discard()
  assert.ok(existsSync(join(project, 'node_modules', 'x.js')))
})

test('a task runs its own version of packages that npm linked', async (t) => {
  const { project, options } = fixture(t)
  const put = (root, path, text) => {
    mkdirSync(join(root, path, '..'), { recursive: true })
    writeFileSync(join(root, path), text)
  }
  const code = (from) => `#!/usr/bin/env node\nmodule.exports = '${from}'\nif (require.main === module) console.log('${from}')\n`
  put(project, '.gitignore', 'node_modules/\n')
  put(project, 'package.json', JSON.stringify({ name: 'root', private: true, workspaces: ['packages/*'] }))
  put(project, 'packages/a/package.json', JSON.stringify({ name: '@s/a', version: '1.0.0', main: 'a.js', bin: { 'run-a': 'a.js' } }))
  put(project, 'packages/a/a.js', code('project'))
  put(project, 'packages/b/package.json', JSON.stringify({ name: 'b', version: '1.0.0', dependencies: { '@s/a': '1.0.0' } }))
  put(project, 'packages/b/b.js', "console.log(require('@s/a'))\n")
  execSync('npm install --offline --no-audit --no-fund', { cwd: project })

  const store = await Store.open({ ...options, link: ['node_modules'] })
  const task = await store.begin('t')
  put(task.root, 'packages/a/a.js', code('task'))
  const b = (root) => execFileSync(process.execPath, ['packages/b/b.js'], { cwd: root, encoding: 'utf8' }).trim()
  const command = (root) => execSync('npx --no-install run-a', { cwd: root, encoding: 'utf8' }).trim()
  assert.deepEqual([b(task.root), command(task.root)], ['task', 'task'])
  assert.deepEqual([b(project), command(project)], ['project', 'project'])
  assert.deepEqual((await task.capture()).changes.map(({ path }) => path), ['packages/a/a.js'])
  // Installs a package in its own copy.
  await task.makePrivate(['node_modules'])
  put(task.root, 'packages/c/package.json', JSON.stringify({ name: 'c', version: '1.0.0', main: 'c.js' }))
  put(task.root, 'packages/c/c.js', '')
  execSync('npm install --offline --no-audit --no-fund', { cwd: task.root })
  assert.ok(existsSync(join(task.root, 'node_modules', 'c', 'c.js')))
  assert.ok(!existsSync(join(project, 'node_modules', 'c')))
  assert.deepEqual([b(task.root), command(task.root), b(project)], ['task', 'task', 'project'])
  await task.discard()
  assert.equal(b(project), 'project')
})
