---
title: Home
hide:
  - navigation
  - toc
---

<div class="landing">
  <section class="landing-hero">
    <div class="landing-hero__copy">
      <p class="eyebrow"><span class="eyebrow__dot"></span> A LIBRARY FOR APPS THAT RUN CODING AGENTS</p>
      <h1 class="landing-title">Several agents, one project, no overwritten work.</h1>
      <p class="landing-hero__lede">Agent Changeset gives each agent its own copy of your project. When an agent is done, it merges the changes and writes them back safely. If two agents changed the same lines, you get a conflict to resolve, not a lost edit.</p>
      <div class="landing-hero__actions">
        <a class="md-button md-button--primary" href="quickstart/">Get started</a>
        <a class="md-button" href="https://github.com/RooAGI/agent-changeset">View on GitHub <span aria-hidden="true">↗</span></a>
      </div>
      <div class="landing-hero__meta"><span>PYTHON</span><span>JAVASCRIPT</span><span>RUST</span><span>APACHE 2.0</span></div>
    </div>

    <div class="execution-visual">
      <div class="execution-visual__top"><span><i></i><i></i><i></i></span><span>EXAMPLE</span></div>
      <div class="execution-flow">
        <div class="flow-node"><span class="flow-node__icon">1</span><div><small>YOUR PROJECT</small><strong>Each agent gets its own copy</strong></div></div>
        <div class="flow-split" aria-hidden="true"><span>↓</span><span>↓</span></div>
        <div class="flow-pair">
          <div class="flow-node flow-node--child"><div><small>AGENT A</small><strong>Fixes the login</strong><code>login.py</code></div></div>
          <div class="flow-node flow-node--child"><div><small>AGENT B</small><strong>Adds a test</strong><code>test_login.py</code></div></div>
        </div>
        <div class="flow-split" aria-hidden="true"><span>↓</span><span>↓</span></div>
        <div class="flow-node flow-node--sandbox"><span class="flow-node__icon">2</span><div><small>YOUR PROJECT</small><strong>Has both changes</strong></div><b>✓</b></div>
      </div>
      <div class="execution-visual__foot"><span><i></i> SAME LINES CHANGED?</span><code>reported as a conflict</code></div>
    </div>
  </section>

  <section class="landing-section landing-section--first">
    <div class="section-heading">
      <p class="eyebrow">THE PROBLEM</p>
      <h2>Agents that share a folder<br><span>get in each other's way.</span></h2>
    </div>
    <div class="compare">
      <article><h3>One shared folder</h3><ul><li>One agent saves over another's edit</li><li>Tests run on half-finished work</li><li>A crash can leave files half written</li><li>Nobody knows which agent changed a file</li></ul></article>
      <article class="compare__with"><h3>With Agent Changeset</h3><ul><li>Overlapping edits are reported as conflicts</li><li>Each agent works and tests in its own copy</li><li>All of a task's files are written, or none</li><li>Every change is recorded with its agent and time</li></ul></article>
    </div>
  </section>

  <section class="landing-section landing-section--code">
    <div class="section-heading">
      <p class="eyebrow">HOW YOU USE IT</p>
      <h2>Three calls in your app:<br><span>begin, merge, land.</span></h2>
      <p>The same library, with the same results, in Python, JavaScript and Rust.</p>
    </div>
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

<div class="landing landing--after-code">
  <p class="landing-next"><a class="text-link" href="quickstart/">Install it and run your first changeset <span aria-hidden="true">→</span></a></p>

  <section class="landing-section">
    <div class="feature-grid">
      <article><span class="feature-number">CONFLICTS</span><h3>You decide what overlaps</h3><p>For each conflict you get all three versions: the original, the project's and the agent's.</p><a href="merging/">Merging and conflicts <span aria-hidden="true">→</span></a></article>
      <article><span class="feature-number">SAFETY</span><h3>Undo, and approve</h3><p>Take a landed change back out. Changes to CI, git hooks and agent settings wait for a person's approval.</p><a href="landing/">Landing, approval and undo <span aria-hidden="true">→</span></a></article>
      <article><span class="feature-number">HISTORY</span><h3>See who changed what</h3><p>Search by agent, file, task or time, and see the exact difference.</p><a href="history/">Who changed what <span aria-hidden="true">→</span></a></article>
    </div>
    <p class="mcp-default-note"><strong>Good to know:</strong> it runs on macOS, Linux and Windows. It needs git installed, but your project does not have to be a git repository. It does not run agents, and it is not a sandbox: use <a href="https://rooagi.github.io/agent-supervisor/">Agent Supervisor</a> to run and confine their processes.</p>
  </section>
</div>
