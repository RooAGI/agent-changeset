---
hide:
  - navigation
  - toc
---

<div class="landing">
  <section class="landing-hero">
    <div class="landing-hero__copy">
      <p class="eyebrow"><span class="eyebrow__dot"></span> ROOAGI · AGENT CHANGESET</p>
      <h1>Let agents work side by side.</h1>
      <p class="landing-hero__lede">Give each agent task its own copy of a project, merge the results, and land them safely. It works with or without git, from Rust, Python and Node.js.</p>
      <div class="landing-hero__actions">
        <a class="md-button md-button--primary" href="quickstart/">Get started</a>
        <a class="md-button" href="https://github.com/RooAGI/agent-changeset">Explore on GitHub <span aria-hidden="true">↗</span></a>
      </div>
      <div class="landing-hero__meta"><span>OPEN SOURCE</span><span>RUST CORE</span><span>PYTHON + NODE.JS</span><span>APACHE 2.0</span></div>
    </div>

    <div class="execution-visual">
      <div class="execution-visual__top"><span><i></i><i></i><i></i></span><span>ONE CHANGESET</span></div>
      <div class="execution-flow">
        <div class="flow-node"><span class="flow-node__icon">1</span><div><small>BEGIN</small><strong>Your project, as it is now</strong></div><b>●</b></div>
        <div class="flow-link">copied to a separate folder</div>
        <div class="flow-node flow-node--child"><span class="flow-node__icon">2</span><div><small>WORK</small><strong>The task's own folder</strong></div><b>●</b></div>
        <div class="flow-link">combined with what changed meanwhile</div>
        <div class="flow-node"><span class="flow-node__icon">3</span><div><small>MERGE</small><strong>Clean, or conflicts to resolve</strong></div><b>●</b></div>
        <div class="flow-link">every file, or none</div>
        <div class="flow-node flow-node--sandbox"><span class="flow-node__icon">4</span><div><small>LAND</small><strong>Ordinary changes in your project</strong></div><b>✓</b></div>
      </div>
      <div class="execution-visual__foot"><span><i></i> RECORDED</span><code>who → what → when</code></div>
    </div>
  </section>

  <section class="capability-ribbon" aria-label="Project highlights">
    <div><strong>Isolated</strong><span>One folder for each task, with uncommitted changes</span></div>
    <div><strong>All or nothing</strong><span>Landings survive crashes and can be undone</span></div>
    <div><strong>Accountable</strong><span>Which agent changed which file, and when</span></div>
    <div><strong>Portable</strong><span>macOS, Linux and Windows, with or without git</span></div>
  </section>

  <section class="landing-section">
    <div class="section-heading">
      <p class="eyebrow">WHY</p>
      <h2>One folder is not enough<br><span>for several agents.</span></h2>
      <p>Agents that share a project folder see each other's half-finished edits, and test a mixture of everyone's work. Agent Changeset keeps them apart until their work is ready.</p>
    </div>
    <div class="feature-grid">
      <article><span class="feature-number">01 / MERGE</span><h3>Conflicts are reported</h3><p>Changes are combined with a three-way merge. Where they overlap, you get the conflict and all three versions. Nothing is silently overwritten.</p><a href="merging/">Merging and conflicts <span aria-hidden="true">→</span></a></article>
      <article><span class="feature-number">02 / LAND</span><h3>Your files stay safe</h3><p>A landing changes every file or none, even if it is interrupted. Changes to CI, git hooks and agent settings wait for approval.</p><a href="landing/">Landing, approval and undo <span aria-hidden="true">→</span></a></article>
      <article><span class="feature-number">03 / HISTORY</span><h3>Ask who changed what</h3><p>Search by agent, file, task or time, and see the difference. Use the library or the read-only command.</p><a href="history/">Who changed what <span aria-hidden="true">→</span></a></article>
    </div>
    <p class="mcp-default-note"><strong>Not a sandbox:</strong> a separate folder does not stop a process from reading or writing elsewhere. Use <a href="https://rooagi.github.io/agent-supervisor/">Agent Supervisor</a> to run and confine the processes that work in a task's folder.</p>
    <a class="text-link" href="design/">Read the guarantees and where they end <span aria-hidden="true">→</span></a>
  </section>
</div>
