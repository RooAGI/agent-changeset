/** The store's configuration. Plain data, so it can come from a JSON file. */
export interface StoreOptions {
  projectRoot: string
  /** Private to the application; no task may read or write it. */
  dataDir: string
  /** Where task folders go. Default: `workspaces` in `dataDir`. */
  workspaceDir?: string
  /** The git program. Default: `git` on the PATH. Needs version 2.38 or newer. */
  git?: string
  /** More files to leave out of snapshots, in `.gitignore` syntax. */
  exclude?: string[]
  /** Ignored files to lend to tasks, in `.gitignore` syntax. Never landed. */
  include?: string[]
  /**
   * Folders a task shares with the project, such as `node_modules`: exact paths,
   * not patterns. Never landed. The task gets a link, and writing through it
   * changes the project's folder, so a sandbox must deny that.
   */
  link?: string[]
  /** Leave out common secrets, caches and system files. Default: true. */
  defaultExcludes?: boolean
  /** For git projects, make task folders worktrees. Default: true. */
  worktrees?: boolean
  limits?: { maxFiles?: number; maxFileBytes?: number; maxTotalBytes?: number }
  /** How long to keep the versions of changed files, for diffs. Default: 30 days; 0 keeps none. */
  history?: { keepContentsDays?: number }
  /**
   * An OpenTelemetry collector (OTLP over HTTP) to report operations to. Nothing
   * is sent unless this is set. Reports hold no paths, labels or contents.
   */
  telemetry?: { endpoint: string; headers?: Record<string, string>; serviceName?: string }
}

/** Who makes a change. Recorded as given; the library cannot check it. */
export interface Actor {
  agent: string
  /** Anything else to find changes by, such as a run or a model. */
  labels?: Record<string, string>
}

export type Action = 'landed' | 'undone' | 'edited' | 'outside' | 'taken_back'

export interface Version {
  oid: string
  kind: 'file' | 'executable' | 'link'
}

export interface FileChange {
  path: string
  kind: 'added' | 'modified' | 'deleted'
  before: Version | null
  after: Version | null
  /** Whether snapshots leave the file out, so its versions are not recorded. */
  withheld: boolean
}

/** One operation that changed the project. */
export interface HistoryRecord {
  id: string
  time_ms: number
  /** `outside`: changed without this library, at some time since `since_ms`. */
  action: Action
  changeset: string | null
  actor: Actor | null
  changes: FileChange[]
  since_ms: number | null
  recovered: boolean
}

/** Every field that is set must match. */
export interface HistoryQuery {
  agent?: string
  labels?: Record<string, string>
  changeset?: string
  /** A file, or a folder and everything in it. */
  path?: string
  action?: Action
  sinceMs?: number
  untilMs?: number
  /** Counting from the newest. */
  limit?: number
}

export type Status = 'open' | 'captured' | 'conflicted' | 'merged' | 'landed'

export type Sensitive =
  | 'ci'
  | 'hook'
  | 'git_settings'
  | 'agent_settings'
  | 'editor_settings'
  | 'outside_link'

export interface Change {
  path: string
  kind: 'added' | 'modified' | 'deleted'
  /** Set if landing this needs approval, and why. */
  sensitive: Sensitive | null
}

export interface Conflict {
  path: string
  /** What git calls it, such as `contents`, `binary` or `modify/delete`. */
  kinds: string[]
  /** Whether the file has conflict markers. If not, it is one side's version. */
  markers: boolean
  /** Copies of each version, relative to the task folder; null if absent. */
  base: string | null
  project: string | null
  task: string | null
}

export interface Skipped {
  path: string
  reason: 'default_exclude' | 'excluded' | 'included' | 'linked' | 'cache' | 'not_utf8' | 'special'
}

export interface Clean {
  outcome: 'clean'
  /** Names this merge; `land` needs it. */
  token: string
  changes: Change[]
}

export interface Conflicts {
  outcome: 'conflicts'
  conflicts: Conflict[]
}

export interface ProjectChanged {
  outcome: 'project_changed'
  paths: string[]
  /** Files edited just after they were landed; the edits were left in place. */
  kept: string[]
  /** Copies of versions that no longer have a place in the project. */
  rescued: string[]
}

export interface Landed {
  outcome: 'landed'
  changes: Change[]
  rescued: string[]
}

export interface NeedsApproval {
  outcome: 'needs_approval'
  changes: Change[]
}

export interface Undone {
  outcome: 'undone'
  changes: Change[]
  rescued: string[]
}

export interface ChangesetInfo {
  id: string
  status: Status
  root: string
  created_ms: number
  actor: Actor | null
  worktree: boolean
  /** Folders the task shares with the project. */
  linked: string[]
  /** Folders that were to be linked, but had no source or no place in the task. */
  missing: string[]
  conflicts: Conflict[]
  can_undo: boolean
}

export interface Recovery {
  folder: string
  changeset: string | null
  direction: 'finished' | 'taken_back'
  changed: { paths: string[]; kept: string[]; rescued: string[] }
}

export interface Edit {
  path: string
  /** The SHA-256 the file must have, in lowercase hex; null if it must not exist. */
  expectedSha256: string | null
  /** The new contents; null deletes the file. */
  content: string | Buffer | null
  /** Default: keep the bit of an existing file. */
  executable?: boolean
}

export interface LandOptions {
  /** Paths of sensitive changes that someone approved. */
  approved?: string[]
  /** Land even if other project files changed since the merge. */
  allowUnrelatedChanges?: boolean
}

export class ChangesetError extends Error {
  /** A stable name, such as `unsupported`, `stale_merge` or `unresolved`. */
  code: string
  paths?: string[]
}

/** One task's isolated copy of the project, and the changes made in it. */
export class Changeset {
  private constructor()
  readonly id: string
  /** The task's folder. */
  readonly root: string
  info(): Promise<ChangesetInfo>
  /** Saves the task's changes, so they survive the loss of its folder. */
  capture(): Promise<{ changes: Change[]; skipped: Skipped[] }>
  /** Combines the task's changes with the project as it is now, in the task folder. */
  merge(): Promise<Clean | Conflicts>
  /**
   * Links more folders, as the `link` option does; such as dependencies installed
   * since. Does nothing where the task already has something.
   */
  link(folders: string[]): Promise<void>
  /**
   * Replaces links to folders of the `link` option with copies of the task's own,
   * so that it can write to them; to install packages, for example. They never land.
   */
  makePrivate(folders: string[]): Promise<void>
  /** The current clean merge, if there is one. */
  merged(): Promise<Clean | null>
  /** Marks conflicts as resolved. Returns the ones that are left. */
  resolve(paths: string[]): Promise<Conflict[]>
  /** Writes a clean merge to the project: every file, or none. */
  land(merged: Clean, options?: LandOptions): Promise<Landed | ProjectChanged | NeedsApproval>
  /** Takes the last landing back out of the project. */
  undo(actor?: Actor): Promise<Undone | ProjectChanged>
  /** Deletes the task folder and its snapshots. */
  discard(): Promise<void>
}

/** The changesets of one project. */
export class Store {
  private constructor()
  static open(options: StoreOptions): Promise<Store>
  readonly projectRoot: string
  /** Interrupted operations that were completed or taken back. */
  recovered(): Recovery[]
  /** Copies the project to a new task folder. The history names `actor` for what lands. */
  begin(id: string, actor?: Actor): Promise<Changeset>
  /** Who changed which project files, and when; newest first. */
  history(query?: HistoryQuery): Promise<HistoryRecord[]>
  /** What a record changed in one file, as a patch. */
  historyDiff(record: string, path: string): Promise<string>
  get(id: string): Promise<Changeset>
  list(): Promise<ChangesetInfo[]>
  /** Edits project files directly, all or none. */
  apply(edits: Edit[], actor?: Actor): Promise<Landed | ProjectChanged>
  usage(): Promise<{ storeBytes: number; workspaceBytes: number }>
  collectGarbage(): Promise<void>
  /** Deletes the store. Refuses if work is not landed, unless forced. */
  destroy(options?: { force?: boolean }): Promise<void>
}
