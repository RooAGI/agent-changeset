import { createRequire } from 'node:module'

const file = `./agent-changeset.${process.platform}-${process.arch}.node`
let native
try {
  native = createRequire(import.meta.url)(file)
} catch (cause) {
  throw new Error(`@rooagi/agent-changeset has no build for ${process.platform}-${process.arch}`, { cause })
}

export class ChangesetError extends Error {
  constructor({ code, message, paths }, cause) {
    super(message, { cause })
    this.name = 'ChangesetError'
    this.code = code
    if (paths) this.paths = paths
  }
}

async function call(work) {
  try {
    return await work()
  } catch (error) {
    let details
    try {
      details = JSON.parse(error.message)
    } catch {
      throw error
    }
    throw new ChangesetError(details, error)
  }
}

export class Changeset {
  #native
  constructor(handle) {
    this.#native = handle
  }
  get id() {
    return this.#native.id
  }
  get root() {
    return this.#native.root
  }
  info() {
    return call(() => this.#native.info())
  }
  capture() {
    return call(() => this.#native.capture())
  }
  link(folders) {
    return call(() => this.#native.link(folders))
  }
  makePrivate(folders) {
    return call(() => this.#native.makePrivate(folders))
  }
  merge() {
    return call(() => this.#native.merge())
  }
  merged() {
    return call(() => this.#native.merged())
  }
  resolve(paths) {
    return call(() => this.#native.resolve(paths))
  }
  land(merged, options) {
    return call(() => this.#native.land(merged.token, options))
  }
  undo(actor) {
    return call(() => this.#native.undo(actor))
  }
  discard() {
    return call(() => this.#native.discard())
  }
}

export class Store {
  #native
  constructor(handle) {
    this.#native = handle
  }
  static async open(options) {
    return new Store(await call(() => native.Store.open(options)))
  }
  get projectRoot() {
    return this.#native.projectRoot
  }
  recovered() {
    return this.#native.recovered()
  }
  async begin(id, actor) {
    return new Changeset(await call(() => this.#native.begin(id, actor)))
  }
  history(query) {
    return call(() => this.#native.history(query))
  }
  historyDiff(record, path) {
    return call(() => this.#native.historyDiff(record, path))
  }
  async get(id) {
    return new Changeset(await call(() => this.#native.get(id)))
  }
  list() {
    return call(() => this.#native.list())
  }
  apply(edits, actor) {
    return call(() =>
      this.#native.apply(
        edits.map(({ path, expectedSha256, content, executable }) => ({
          path,
          expectedSha256: expectedSha256 ?? undefined,
          content: content ?? undefined,
          executable
        })),
        actor
      )
    )
  }
  usage() {
    return call(() => this.#native.usage())
  }
  collectGarbage() {
    return call(() => this.#native.collectGarbage())
  }
  destroy({ force = false } = {}) {
    return call(() => this.#native.destroy(force))
  }
}
