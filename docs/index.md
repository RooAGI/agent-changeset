---
title: Home
hide:
  - navigation
  - toc
---

<div class="home">
  <header class="home-intro">
    <h1>Several agents, one project, no overwritten work.</h1>
    <div>
      <p>Agent Changeset is a library for apps that run coding agents. Each agent works in its own copy of the project. Finished changes are merged and written back safely.</p>
      <p class="home-actions"><a class="home-button" href="quickstart/">Get started</a> <a href="https://github.com/RooAGI/agent-changeset">View on GitHub</a></p>
    </div>
  </header>

  <section class="stage" data-stage aria-label="Example: two agents edit one file">
    <p class="home-hidden">Agent A and agent B each get a copy of login.py. If they change different lines, the project ends up with both changes. If they change the same line, a conflict is reported, someone settles it, and the result is written to the project.</p>
    <div class="stage__bar">
      <div class="stage__choice" role="group" aria-label="Example">
        <button type="button" data-scene="apart" aria-pressed="true">Different lines</button>
        <button type="button" data-scene="same" aria-pressed="false">Same line</button>
      </div>
      <button type="button" class="stage__play" data-play>Play</button>
    </div>
    <div class="stage__cards" aria-hidden="true">
      <div class="file file--a" data-card="a"><div class="file__top"><b>Agent A</b><span>own copy</span></div><div class="file__code"></div></div>
      <div class="file file--project" data-card="project"><div class="file__top"><b>Your project</b><span>login.py</span></div><div class="file__code"></div></div>
      <div class="file file--b" data-card="b"><div class="file__top"><b>Agent B</b><span>own copy</span></div><div class="file__code"></div></div>
    </div>
    <div class="stage__steps" role="group" aria-label="Step">
      <button type="button" data-step="0">Begin</button><button type="button" data-step="1">Work</button><button type="button" data-step="2">Merge</button><button type="button" data-step="3">Land</button>
    </div>
    <p class="stage__caption" data-caption>Each agent gets its own copy of the project.</p>
  </section>
  <p class="home-small stage-note">This is an animation. Our tests run the same example with the real library and get these results. A real conflict also has git's <code>&lt;&lt;&lt;&lt;&lt;&lt;&lt;</code> markers.</p>

  <section class="home-code">
    <h2>In your app, that is three calls</h2>
    <p>The same library, with the same results, in Python, JavaScript and Rust.</p>
  </section>
</div>

=== "Python"

    ```python
    from agent_changeset import Actor, Store

    store = Store("/path/to/project", "/path/to/app-data")

    task = store.begin("fix-login", Actor("agent-a"))    # 1. a copy for this agent
    run_agent(task.root)                                 #    your agent works there

    merged = task.merge()                                # 2. combine with the project
    if merged["outcome"] == "clean":
        task.land(merged)                                # 3. write it to the project
    else:
        print(merged["conflicts"])                       #    or resolve what overlaps
    ```

=== "JavaScript"

    ```js
    import { Store } from '@rooagi/agent-changeset'

    const store = await Store.open({ projectRoot: '/path/to/project', dataDir: '/path/to/app-data' })

    const task = await store.begin('fix-login', { agent: 'agent-a' }) // 1. a copy for this agent
    await runAgent(task.root) //                                         your agent works there

    const merged = await task.merge() //                                 2. combine with the project
    if (merged.outcome === 'clean') {
      await task.land(merged) //                                         3. write it to the project
    } else {
      console.log(merged.conflicts) //                                   or resolve what overlaps
    }
    ```

=== "Rust"

    ```rust
    use agent_changeset::{Actor, LandOptions, Merge, Store, StoreOptions};

    let store = Store::open(StoreOptions::new("/path/to/project", "/path/to/app-data"))?;

    let task = store.begin_as("fix-login", Actor::new("agent-a"))?; // 1. a copy for this agent
    run_agent(task.root())?;                                        //    your agent works there

    match task.merge()? {                                           // 2. combine with the project
        Merge::Clean(merged) => {
            task.land(&merged, LandOptions::default())?;            // 3. write it to the project
        }
        Merge::Conflicts(conflicts) => println!("{conflicts:?}"),   //    or resolve what overlaps
    }
    ```

<div class="home">
  <p class="home-next"><a href="quickstart/">Install it and run your first changeset</a></p>

  <section class="crash" data-crash>
    <h2>No half-finished changes after a power cut</h2>
    <p>An agent changed 6 files, and they are being written to your project. After 3 of them, the power goes out.</p>
    <p class="home-hidden">Without Agent Changeset, 3 files are new and 3 are old after the restart, and the project is broken. With it, the other 3 files are written after the restart, and all 6 are new.</p>
    <div class="crash__sides" aria-hidden="true">
      <div class="crash__side"><h3>Files written one by one</h3><div class="crash__files"></div><p class="crash__result crash__result--bad">3 new, 3 old. The project is broken.</p></div>
      <div class="crash__side"><h3>With Agent Changeset</h3><div class="crash__files"></div><p class="crash__result crash__result--good">All 6 new. It finished the change.</p></div>
    </div>
    <div class="crash__bar"><p data-crash-status>After the restart</p><button type="button" class="home-button" data-crash-button>Play</button></div>
    <p class="home-small">The change is finished when your app next opens the project. If no file was replaced before the power cut, all 6 stay old instead. This is an animation; we tested the library with <a href="testing/">4,500 simulated power cuts</a> on Linux.</p>
  </section>

  <section class="home-split home-split--flip" data-log>
    <div>
      <h2>Ask who changed a file</h2>
      <p>Every landing is recorded with its agent, files and time. Changes made by people or other programs show up too, as <code>outside</code>.</p>
      <div class="stage__choice" role="group" aria-label="Show changes by">
        <button type="button" data-who="" aria-pressed="true">Everyone</button>
        <button type="button" data-who="agent-a" aria-pressed="false">agent-a</button>
        <button type="button" data-who="agent-b" aria-pressed="false">agent-b</button>
        <button type="button" data-who="outside" aria-pressed="false">outside</button>
      </div>
      <p class="home-small"><a href="history/">Search by file, task, label or time</a></p>
    </div>
    <div class="log">
      <p class="log__command"><code data-log-command>agent-changeset history --config app.json</code></p>
      <ol>
        <li data-by="agent-b"><time>14:32</time><b>agent-b</b><span>M login.py</span></li>
        <li data-by="agent-a"><time>14:31</time><b>agent-a</b><span>M login.py</span></li>
        <li data-by="outside"><time>14:20</time><b>outside</b><span>M README.md</span></li>
        <li data-by="agent-a"><time>13:58</time><b>agent-a</b><span>A tests/test_login.py</span></li>
        <li data-by="agent-b"><time>13:40</time><b>agent-b</b><span>D old_login.py</span></li>
      </ol>
    </div>
  </section>

  <section class="home-facts">
    <h2>Before you start</h2>
    <dl>
      <div><dt>Runs on</dt><dd>macOS, Linux and Windows</dd></div>
      <div><dt>Needs git</dt><dd>The git program, 2.38 or newer. Your project does not have to be a git repository.</dd></div>
      <div><dt>Asks first</dt><dd>Changes to CI, git hooks and agent settings wait for <a href="landing/#approval">approval</a>.</dd></div>
      <div><dt>Is not a sandbox</dt><dd>Use <a href="https://rooagi.github.io/agent-supervisor/">Agent Supervisor</a> to run and confine the agents' processes.</dd></div>
    </dl>
  </section>
</div>
