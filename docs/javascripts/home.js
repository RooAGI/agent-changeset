// The animations on the home page. test_the_example_on_the_home_page in
// bindings/python/tests checks that the library does what the first one shows. Without motion, the steps can still be chosen.
(() => {
  const FILE = [
    "def login(user, password):",
    "  session = connect()",
    "  check(user, password)",
    "  session.open(user)",
    '  log("signed in")',
    "  return session",
  ];
  const TIMEOUT = "  session = connect(timeout=30)";
  const SCENES = {
    apart: {
      a: { line: 1, text: TIMEOUT },
      b: { line: 4, text: '  log("signed in", user)' },
      captions: [
        "Each agent gets its own copy of the project.",
        "They edit at the same time. Your project stays as it was.",
        "Agent A lands first. Agent B's copy picks up that change.",
        "Your project has both changes.",
      ],
    },
    same: {
      a: { line: 1, text: TIMEOUT },
      b: { line: 1, text: "  session = connect(retries=3)" },
      both: "  session = connect(timeout=30, retries=3)",
      captions: [
        "Each agent gets its own copy of the project.",
        "This time, both change the same line.",
        "Agent A lands first. Agent B's merge reports a conflict and shows both versions.",
        "You or an agent settle the line, and the result lands. Neither edit was lost.",
      ],
    },
  };
  const still = window.matchMedia("(prefers-reduced-motion: reduce)");
  const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
  const press = (buttons, chosen) => buttons.forEach((b) => b.setAttribute("aria-pressed", String(b === chosen)));

  // The rows of each card once a step is over: [text, whose change].
  function rows(scene, step) {
    const { a, b, both } = SCENES[scene];
    const file = (...changes) => {
      const result = FILE.map((text) => [text, ""]);
      for (const [line, text, who] of changes) result[line] = [text, who];
      return result;
    };
    const mine = [a.line, a.text, "a"];
    const other = [b.line, b.text, "b"];
    if (step === 0) return { a: file(), project: file(), b: file() };
    if (step === 1) return { a: file(mine), project: file(), b: file(other) };
    if (!both) return { a: file(mine), project: step === 3 ? file(mine, other) : file(mine), b: file(mine, other) };
    if (step === 3) {
      const settled = file([b.line, both, "both"]);
      return { a: file(mine), project: settled, b: settled };
    }
    const conflict = file(mine);
    conflict.splice(b.line + 1, 0, [b.text, "b"]);
    return { a: file(mine), project: file(mine), b: conflict };
  }

  function stage(root) {
    const cards = Object.fromEntries([...root.querySelectorAll("[data-card]")].map((card) => [card.dataset.card, card]));
    const steps = [...root.querySelectorAll("[data-step]")];
    const scenes = [...root.querySelectorAll("[data-scene]")];
    const play = root.querySelector("[data-play]");
    const caption = root.querySelector("[data-caption]");
    let scene = "apart";
    let step = 0;
    let playing = false;
    let finished = false;
    let visible = false;
    let run = 0; // A newer run ends the older one.

    const row = (card, line) => cards[card].querySelectorAll(".row")[line];

    function show(at, only = Object.keys(cards)) {
      const all = rows(scene, at);
      for (const name of only) {
        cards[name].querySelector(".file__code").replaceChildren(
          ...all[name].map(([text, who]) => {
            const element = document.createElement("div");
            element.className = who ? `row row--${who}` : "row";
            element.textContent = text;
            return element;
          }),
        );
      }
    }

    function label() {
      steps.forEach((button, i) => {
        button.classList.toggle("is-done", i < step);
        if (i === step) button.setAttribute("aria-current", "step");
        else button.removeAttribute("aria-current");
      });
      caption.textContent = SCENES[scene].captions[step];
      play.textContent = playing ? "Pause" : finished ? "Replay" : "Play";
      press(scenes, scenes.find((button) => button.dataset.scene === scene));
    }

    function clear() {
      root.querySelectorAll(".flying").forEach((element) => element.remove());
      for (const card of Object.values(cards)) {
        card.getAnimations().forEach((animation) => animation.cancel());
        card.classList.remove("is-conflict", "is-landed");
      }
    }

    async function fly(from, to) {
      const box = root.getBoundingClientRect();
      const start = from.getBoundingClientRect();
      const end = to.getBoundingClientRect();
      const copy = from.cloneNode(true);
      copy.classList.add("flying");
      Object.assign(copy.style, { left: `${start.left - box.left}px`, top: `${start.top - box.top}px`, width: `${start.width}px` });
      root.append(copy);
      const move = `translate(${end.left - start.left}px, ${end.top - start.top}px)`;
      await copy
        .animate([{ transform: "none" }, { transform: "scale(1.04)", offset: 0.18 }, { transform: move }], {
          duration: 900,
          easing: "cubic-bezier(.5, 0, .2, 1)",
        })
        .finished.catch(() => {});
      copy.remove();
    }

    async function type(card, change, going) {
      const element = row(card, change.line);
      const old = FILE[change.line];
      let same = 0;
      while (old[same] === change.text[same]) same += 1;
      element.className = `row row--${card} is-typing`;
      for (let end = same; end <= change.text.length && going(); end += 1) {
        element.textContent = change.text.slice(0, end);
        await sleep(55);
      }
      if (going()) element.classList.remove("is-typing");
    }

    // Moves from the end of the step before to the end of this one.
    async function animate(going) {
      const { a, b, both } = SCENES[scene];
      if (step === 0) {
        show(0);
        const middle = cards.project.getBoundingClientRect();
        await Promise.all(
          [cards.a, cards.b].map((card) => {
            const place = card.getBoundingClientRect();
            const from = `translate(${middle.left - place.left}px, ${middle.top - place.top}px)`;
            return card
              .animate([{ transform: from, opacity: 0 }, { transform: from, opacity: 1, offset: 0.15 }, { transform: "none", opacity: 1 }], {
                duration: 1200,
                easing: "cubic-bezier(.5, 0, .2, 1)",
              })
              .finished.catch(() => {});
          }),
        );
        return;
      }
      show(step - 1);
      if (step === 1) {
        await Promise.all([type("a", a, going), type("b", b, going)]);
      } else if (step === 2) {
        await fly(row("a", a.line), row("project", a.line));
        if (!going()) return;
        show(2, ["project"]);
        await sleep(250);
        if (!going()) return;
        await fly(row("project", a.line), row("b", a.line));
        if (!going()) return;
        show(2, ["b"]);
        if (both) cards.b.classList.add("is-conflict");
      } else {
        if (both) {
          show(3, ["b"]);
          await sleep(900);
          if (!going()) return;
        }
        await fly(row("b", b.line), row("project", b.line));
      }
    }

    async function go(to) {
      const id = ++run;
      const going = () => id === run && root.isConnected;
      step = to;
      for (;;) {
        clear();
        label();
        if (!still.matches) await animate(going);
        if (!going()) return;
        show(step);
        cards.project.classList.toggle("is-landed", step === 3);
        if (!playing) return;
        await sleep(step === 3 ? 3200 : 1700);
        if (!going()) return;
        if (!playing) return;
        if (step < 3) {
          step += 1;
        } else if (scene === "apart") {
          scene = "same";
          step = 0;
        } else {
          playing = false;
          finished = true;
          label();
          return;
        }
      }
    }

    steps.forEach((button) =>
      button.addEventListener("click", () => {
        playing = false;
        finished = false;
        go(Number(button.dataset.step));
      }),
    );
    scenes.forEach((button) =>
      button.addEventListener("click", () => {
        scene = button.dataset.scene;
        playing = !still.matches;
        finished = false;
        go(still.matches ? 3 : 0);
      }),
    );
    play.addEventListener("click", () => {
      if (playing) {
        playing = false; // The step that is moving comes to its end.
        label();
        return;
      }
      const from = finished ? 0 : (step + 1) % 4;
      if (finished) scene = "apart";
      finished = false;
      playing = true;
      go(from);
    });

    show(0);
    label();
    if (still.matches) {
      play.hidden = true;
      go(3);
      return;
    }
    // Starts when it is seen, and rests while it is not.
    let resting = true;
    new IntersectionObserver(([entry]) => {
      if (entry.isIntersecting === visible) return;
      visible = entry.isIntersecting;
      if (visible && resting) {
        resting = false;
        playing = true;
        go(step);
      } else if (!visible && playing) {
        resting = true;
        playing = false;
        label();
      }
    }, { threshold: 0.35 }).observe(root);
  }

  function crash(root) {
    const button = root.querySelector("[data-crash-button]");
    const status = root.querySelector("[data-crash-status]");
    const disk = root.querySelector(".disk");
    const names = ["login.py", "session.py", "users.py", "test_login.py", "config.toml", "README.md"];
    const files = names.map((name) => {
      const file = document.createElement("div");
      file.className = "disk__file";
      file.append(name, document.createElement("b"));
      return file;
    });
    disk.querySelector(".disk__files").append(...files);
    const set = (file, state) => {
      file.classList.toggle("is-staged", state === "staged");
      file.classList.toggle("is-new", state === "new");
      file.lastChild.textContent = state === "new" ? "new version" : "old version";
    };
    files.forEach((file) => set(file, "old"));
    let phase = "idle";
    let run = 0;

    async function land() {
      const id = ++run;
      files.forEach((file) => set(file, "old"));
      phase = "staging";
      button.textContent = "Cut the power";
      status.textContent = "Saving the new versions next to the old ones.";
      for (const file of files) {
        await sleep(380);
        if (id !== run) return;
        set(file, "staged");
      }
      await sleep(500);
      if (id !== run) return;
      phase = "swapping";
      status.textContent = "Replacing the files, one at a time.";
      for (const file of files) {
        await sleep(650);
        if (id !== run) return;
        set(file, "new");
      }
      phase = "idle";
      status.textContent = "Landed. All 6 files are the new version.";
      button.textContent = "Land again";
    }

    async function cut() {
      const id = ++run;
      const finish = phase === "swapping";
      phase = "dark";
      button.disabled = true;
      disk.classList.add("is-dark");
      status.textContent = "The power is off.";
      await sleep(1300);
      if (id !== run) return;
      disk.classList.remove("is-dark");
      status.textContent = "The app opens the store again and finds an interrupted landing.";
      await sleep(1500);
      for (const file of files) {
        if (finish && !file.classList.contains("is-new")) await sleep(300);
        set(file, finish ? "new" : "old");
      }
      status.textContent = finish
        ? "Some files were already replaced, so it finished the rest. All 6 are the new version."
        : "No file was replaced yet, so it took the landing back. All 6 are the old version.";
      phase = "idle";
      button.disabled = false;
      button.textContent = "Land again";
    }

    button.addEventListener("click", () => (phase === "idle" ? land() : cut()));
  }

  function log(root) {
    const buttons = [...root.querySelectorAll("[data-who]")];
    const command = root.querySelector("[data-log-command]");
    buttons.forEach((button) =>
      button.addEventListener("click", () => {
        const who = button.dataset.who;
        press(buttons, button);
        root.querySelectorAll("[data-by]").forEach((item) => {
          item.hidden = who !== "" && item.dataset.by !== who;
        });
        const filter = who === "" ? "" : who === "outside" ? " --action outside" : ` --agent ${who}`;
        command.textContent = `agent-changeset history --config app.json${filter}`;
      }),
    );
  }

  // The theme replaces the page without loading it again.
  document$.subscribe(() => {
    for (const [name, start] of [["stage", stage], ["crash", crash], ["log", log]]) {
      const root = document.querySelector(`[data-${name}]`);
      if (root && !root.dataset.ready) {
        root.dataset.ready = "true";
        start(root);
      }
    }
  });
})();
