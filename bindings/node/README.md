# Agent Changeset for Node.js

Give each agent task its own copy of a project, merge the results, and land them
safely. See the [main README](https://github.com/RooAGI/agent-changeset) for what
it does and its limits. Needs Node.js 20 and git 2.38, or newer.

```sh
npm install @rooagi/agent-changeset
```

It includes builds for macOS (Apple and Intel processors), Linux with glibc 2.28
or newer (x64 and arm64) and Windows (x64), and TypeScript types.

```js
import { Store } from '@rooagi/agent-changeset'

const store = await Store.open({ projectRoot: '/path/to/project', dataDir: '/path/to/app-data' })
const task = await store.begin('task-42', { agent: 'writer', labels: { run: '7' } })
await runAgent(task.root) // your code; the agent works in this folder

const merged = await task.merge()
if (merged.outcome === 'clean') {
  const landing = await task.land(merged) // landed, project_changed or needs_approval
} else {
  // fix merged.conflicts, call task.resolve, merge again
}
```

See the [Node.js API](https://rooagi.github.io/agent-changeset/node-api/).
