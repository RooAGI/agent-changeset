// The animations. For the one with two agents, test_the_example_in_the_docs in
// bindings/python/tests checks that the library does what it shows. Without motion, the steps can still be chosen.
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

  // Replays a recording made by bindings/python/examples/twelve_agents.py. Each
  // picture depends only on the time, so it can be stopped, resized and repeated.
  const COLORS = ["#fab387", "#f9e2af", "#cfe88a", "#8fdc8a", "#7fe0c8", "#89dceb", "#5fb8f5", "#8aa5ff", "#b4a5ff", "#d99cf7", "#f7a8dc", "#f5e0dc"];
  const RED = "#ff6b8b";
  const START = 1300; // The copies go out.
  const LENGTH = 9000; // The whole run, in the time of the replay.
  const FLIGHT = 750;
  const END = START + LENGTH + FLIGHT + 900;

  async function wall(root) {
    const canvas = root.querySelector("canvas");
    const play = root.querySelector("[data-wall-play]");
    const counts = Object.fromEntries([...root.querySelectorAll("[data-count]")].map((e) => [e.dataset.count, e]));
    const conflictCount = root.querySelector(".wall__conflict");
    const run = await (await fetch(new URL(root.dataset.wall, location.href))).json();
    const last = run.events[run.events.length - 1].at;
    const when = (at) => START + (at / last) * LENGTH;
    const flights = []; // One for each change that lands.
    const clashes = [];
    const done = [];
    for (const { at, agent, kind, files } of run.events) {
      if (kind === "landed") {
        done[agent] = when(at);
        files.forEach((file, i) => flights.push({ agent, file, from: when(at) + i * 45 }));
      } else if (kind === "conflict") {
        files.forEach((file) => clashes.push({ agent, file, from: when(at) }));
      }
    }
    const owners = Array.from({ length: run.files }, () => []);
    flights.forEach((flight) => owners[flight.file].push({ agent: flight.agent, at: flight.from + FLIGHT }));
    for (const clash of clashes) clash.until = owners[clash.file].find((owner) => owner.agent === clash.agent).at;

    const context = canvas.getContext("2d");
    let width = 0;
    let height = 0;
    let time = END;
    let frame = 0;
    let before = 0;
    let playing = false;
    let visible = false;
    let resume = true;

    const ease = (t) => (t < 0.5 ? 4 * t ** 3 : 1 - (-2 * t + 2) ** 3 / 2);
    const part = (from, length) => Math.min(1, Math.max(0, (time - from) / length));

    function layout() {
      const columns = width < 640 ? 9 : 15;
      const rows = run.files / columns;
      const edge = width < 640 ? 62 : 84;
      const size = Math.min((width - 48) / columns, (height - 2 * edge) / rows);
      const left = (width - size * columns) / 2;
      const top = (height - size * rows) / 2;
      const half = run.agents / 2;
      const spread = Math.min(width - 60, size * columns * 1.25);
      return {
        size,
        box: [left, top, size * columns, size * rows],
        tile: (file) => [left + (file % columns) * size, top + Math.floor(file / columns) * size],
        agent: (agent) => [
          (width - spread) / 2 + ((agent % half) + 0.5) * (spread / half),
          agent < half ? edge * 0.45 : height - edge * 0.45,
        ],
      };
    }

    function square(x, y, size, color) {
      context.fillStyle = color;
      context.beginPath();
      context.roundRect(x, y, size, size, size * 0.16);
      context.fill();
    }

    function draw() {
      const { size, box, tile, agent: place } = layout();
      const gap = Math.max(2, size * 0.09);
      const inner = size - gap;
      context.clearRect(0, 0, width, height);

      for (let file = 0; file < run.files; file += 1) {
        const [x, y] = tile(file);
        const here = owners[file].filter((owner) => time >= owner.at);
        const clash = clashes.find((c) => c.file === file && time >= c.from + FLIGHT && time < c.until);
        const newest = here.length ? here[here.length - 1].at : -Infinity;
        const pop = 1 + 0.32 * (1 - part(newest, 380)) * (here.length ? 1 : 0);
        const wide = inner * (clash ? 1.06 + 0.1 * Math.sin((time - clash.from) / 130) : pop);
        const [a, b] = [x + (size - wide) / 2, y + (size - wide) / 2];
        square(a, b, wide, clash ? RED : here.length ? COLORS[here[0].agent] : "#363750");
        if (!clash && here.length > 1) {
          // Both agents' changes are in this file.
          context.save();
          context.beginPath();
          context.moveTo(a + wide, b);
          context.lineTo(a + wide, b + wide);
          context.lineTo(a, b + wide);
          context.clip();
          square(a, b, wide, COLORS[here[1].agent]);
          context.restore();
        }
      }
      // A ring, so that the conflict is seen, and once more when it is settled.
      for (const clash of clashes) {
        const [x, y] = tile(clash.file);
        const ring = (from, color) => {
          const t = part(from, 900);
          if (t <= 0 || t >= 1) return;
          context.globalAlpha = 1 - t;
          context.strokeStyle = color;
          context.lineWidth = 4;
          context.beginPath();
          context.arc(x + size / 2, y + size / 2, size * (0.6 + 2.2 * t), 0, 7);
          context.stroke();
          context.globalAlpha = 1;
        };
        ring(clash.from + FLIGHT, RED);
        ring(clash.until, "#ffffff");
      }

      for (let agent = 0; agent < run.agents; agent += 1) {
        const [x, y] = place(agent);
        const color = COLORS[agent];
        const got = part(150 + agent * 40, 800);
        if (got > 0 && got < 1) {
          // Its own copy of the project.
          const t = ease(got);
          context.globalAlpha = 0.75 * (1 - t);
          context.strokeStyle = color;
          context.lineWidth = 2;
          const [w, h] = [box[2] * (1 - t), box[3] * (1 - t)];
          const middle = [box[0] + box[2] / 2, box[1] + box[3] / 2];
          context.strokeRect(middle[0] + (x - middle[0]) * t - w / 2, middle[1] + (y - middle[1]) * t - h / 2, w, h);
          context.globalAlpha = 1;
        }
        const radius = width < 640 ? 9 : 12;
        const finished = time >= done[agent];
        context.fillStyle = color;
        context.beginPath();
        context.arc(x, y, finished ? radius * (1 + 0.6 * (1 - part(done[agent], 400))) : radius * 0.62, 0, 7);
        context.fill();
        if (!finished) {
          const turn = time / 260 + agent;
          context.strokeStyle = color;
          context.lineWidth = 2.5;
          context.beginPath();
          context.arc(x, y, radius * 1.25, turn, turn + 4);
          context.stroke();
        }
      }

      const fly = ({ agent, file, from }) => {
        const t = part(from, FLIGHT);
        if (t <= 0 || t >= 1) return;
        const [x0, y0] = place(agent);
        const [tx, ty] = tile(file);
        const [x1, y1] = [tx + size / 2, ty + size / 2];
        const bend = [(x0 + x1) / 2 + (y1 - y0) * 0.22, (y0 + y1) / 2 - (x1 - x0) * 0.12];
        const at = (u) => [
          (1 - u) ** 2 * x0 + 2 * u * (1 - u) * bend[0] + u * u * x1,
          (1 - u) ** 2 * y0 + 2 * u * (1 - u) * bend[1] + u * u * y1,
        ];
        context.strokeStyle = COLORS[agent];
        context.lineCap = "round";
        for (let i = 0; i < 9; i += 1) {
          context.globalAlpha = 0.5 * (1 - i / 9);
          context.lineWidth = inner * 0.34 * (1 - i / 10);
          context.beginPath();
          context.moveTo(...at(ease(Math.max(0, t - i * 0.022))));
          context.lineTo(...at(ease(Math.max(0, t - (i + 1) * 0.022))));
          context.stroke();
        }
        context.globalAlpha = 1;
        const [x, y] = at(ease(t));
        const wide = inner * 0.6;
        square(x - wide / 2, y - wide / 2, wide, COLORS[agent]);
      };
      clashes.forEach(fly);
      flights.forEach(fly);

      const open = clashes.filter((clash) => time >= clash.from + FLIGHT);
      counts.changes.textContent = flights.filter((flight) => time >= flight.from + FLIGHT).length;
      counts.conflicts.textContent = open.length;
      const unsettled = open.some((clash) => time < clash.until);
      conflictCount.classList.toggle("is-open", unsettled);
      const name = open.length === 1 ? "conflict" : "conflicts";
      conflictCount.querySelector("dt").textContent = open.length && !unsettled ? `${name}, resolved` : name;
    }

    function tick(now) {
      if (!playing || !root.isConnected) return;
      time = Math.min(END, time + Math.min(50, now - before));
      before = now;
      if (time === END) set(false);
      draw();
      if (playing) frame = requestAnimationFrame(tick);
    }

    function set(value) {
      playing = value;
      play.textContent = playing ? "Pause" : time >= END ? "Replay" : "Play";
      cancelAnimationFrame(frame);
      if (playing) {
        before = performance.now();
        frame = requestAnimationFrame(tick);
      }
    }

    new ResizeObserver(() => {
      const scale = window.devicePixelRatio || 1;
      width = canvas.clientWidth;
      height = canvas.clientHeight;
      canvas.width = width * scale;
      canvas.height = height * scale;
      context.setTransform(scale, 0, 0, scale, 0, 0);
      draw();
    }).observe(canvas);

    if (still.matches) {
      play.hidden = true;
      return;
    }
    time = 0;
    play.addEventListener("click", () => {
      if (!playing && time >= END) time = 0;
      resume = false;
      set(!playing);
    });
    new IntersectionObserver(([entry]) => {
      if (entry.isIntersecting === visible) return;
      visible = entry.isIntersecting;
      if (visible && resume) {
        resume = false;
        set(true);
      } else if (!visible && playing) {
        resume = true;
        set(false);
      }
    }, { threshold: 0.3 }).observe(canvas);
  }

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

  // The page shows the end of it; the animation leads there.
  function crash(root) {
    const button = root.querySelector("[data-crash-button]");
    const status = root.querySelector("[data-crash-status]");
    const [without, using] = [...root.querySelectorAll(".crash__files")].map((side) => {
      const files = Array.from({ length: 6 }, () => document.createElement("div"));
      side.append(...files);
      return files;
    });
    const set = (file, isNew) => {
      file.className = isNew ? "crash__file is-new" : "crash__file";
      file.textContent = isNew ? "new" : "old";
    };
    const end = () => {
      without.forEach((file, i) => set(file, i < 3));
      using.forEach((file) => set(file, true));
    };
    end();
    if (still.matches) {
      button.hidden = true;
      return;
    }

    async function play() {
      button.disabled = true;
      root.classList.add("is-running");
      [...without, ...using].forEach((file) => set(file, false));
      status.textContent = "Writing 6 files…";
      await sleep(1100);
      for (let i = 0; i < 3; i += 1) {
        set(without[i], true);
        set(using[i], true);
        await sleep(650);
      }
      root.classList.add("is-dark");
      status.textContent = "Power cut";
      await sleep(1900);
      root.classList.remove("is-dark");
      status.textContent = "After the restart";
      await sleep(1100);
      for (let i = 3; i < 6; i += 1) {
        set(using[i], true);
        await sleep(450);
      }
      end();
      root.classList.remove("is-running");
      button.disabled = false;
      button.textContent = "Replay";
    }

    button.addEventListener("click", play);
    const seen = new IntersectionObserver(([entry]) => {
      if (!entry.isIntersecting) return;
      seen.disconnect();
      if (!button.disabled) play();
    }, { threshold: 0.5 });
    seen.observe(root.querySelector(".crash__sides"));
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
    for (const [name, start] of [["wall", wall], ["stage", stage], ["crash", crash], ["log", log]]) {
      const root = document.querySelector(`[data-${name}]`);
      if (root && !root.dataset.ready) {
        root.dataset.ready = "true";
        start(root);
      }
    }
  });
})();
