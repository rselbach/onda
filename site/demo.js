// Local simulation. No microphone, clipboard or shell access.
(() => {
  const demo = document.querySelector(".demo");
  const $ = (selector) => demo.querySelector(selector);
  const tabs = [...demo.querySelectorAll(".tabs button")];
  const apps = [...demo.querySelectorAll(".app")];
  const bars = [...demo.querySelectorAll(".meter i")];
  const pulse = $(".pulse"),
    play = $(".play"),
    lines = $(".lines"),
    cancel = $(".cancel");
  const still = matchMedia("(prefers-reduced-motion: reduce)");
  const examples = [
    [
      [650, "Fix"],
      [910, "the"],
      [1330, "study"],
      [1790, "group"],
      [2410, "schedule"],
    ],
    [
      [700, "Skip"],
      [1250, "sessions"],
      [1550, "that"],
      [1860, "have"],
      [2290, "already"],
      [2830, "started."],
    ],
    [
      [540, "In"],
      [780, "the"],
      [1240, "library"],
      [1520, "at"],
      [1930, "three."],
      [2510, "I"],
      [2870, "saved"],
      [3130, "us"],
      [3340, "a"],
      [3780, "table"],
      [4050, "by"],
      [4270, "the"],
      [4790, "window."],
    ],
  ];
  let selected = 0,
    elapsed = 0,
    frame = 0,
    start = 0,
    mode = "ready";
  let release,
    finish,
    samples,
    rendered = "",
    lineWidth,
    previousLine = "";
  const context = document.createElement("canvas").getContext("2d");

  function waveform() {
    release = examples[selected].at(-1)[0] + 900;
    finish = release + 390;
    samples = [];
    let d = "";
    for (let i = 0; i < 192; i++) {
      const t = (i / 191) * release;
      const voice = examples[selected].reduce((sum, [end, word]) => {
        const spread = 68 + word.length * 13;
        const peak = 0.54 + 0.32 * Math.abs(Math.sin(end * 0.01)) + word.length * 0.024;
        return sum + peak * Math.exp(-(((t - end + 65) / spread) ** 2));
      }, 0);
      const level = Math.min(
        1,
        voice * (0.33 + 0.67 * Math.abs(Math.sin(i * 12.37 + Math.cos(i * 9.8) + selected))),
      );
      samples.push(level);
      const height = 1 + Math.round(60 * level);
      d += "M" + (22.5 + i * 5) + " " + (70 - height) + "v" + 2 * height;
    }
    $("#signal").setAttribute("d", d);
  }

  // Wrap against the expanded pill, even while it is growing. Keep the last two rows.
  function measure() {
    const style = getComputedStyle(pulse);
    context.font = style.fontWeight + " " + style.fontSize + " " + style.fontFamily;
    lineWidth =
      Math.min(420, $(".dock").clientWidth) -
      2 * parseFloat(style.paddingLeft) -
      3 * parseFloat(style.gap) -
      $(".meter").offsetWidth -
      cancel.offsetWidth -
      $(".timer").offsetWidth -
      2;
    rendered = previousLine = "";
    showWords();
  }
  function showWords() {
    const words = examples[selected].filter(([at]) => at <= elapsed).map(([, w]) => w);
    const text = words.join(" ");
    if (rendered === text && (text || pulse.classList.contains("compact"))) return;
    pulse.classList.toggle("compact", !text);
    const rows = [];
    for (const word of words) {
      if (!rows.length || context.measureText(rows.at(-1) + " " + word).width > lineWidth)
        rows.push(word);
      else rows[rows.length - 1] += " " + word;
    }
    pulse.classList.toggle("long", rows.length > 1);
    lines.replaceChildren();
    if (rows.length > 1) {
      const top = document.createElement("div");
      top.className = "earlier";
      top.textContent = rows.at(-2);
      lines.append(top);
    }
    if (words.length) {
      const bottom = document.createElement("div");
      const tail = document.createElement("span");
      tail.textContent = words.at(-1);
      if (mode === "playing" && text.length > rendered.length) tail.className = "fresh";
      bottom.append(rows.at(-1).slice(0, -tail.textContent.length), tail);
      lines.append(bottom);
      if (mode === "playing" && rows.length > 1 && previousLine !== rows.at(-2)) {
        lines.classList.remove("roll");
        void lines.offsetWidth;
        lines.classList.add("roll");
      }
    }
    previousLine = rows.at(-2) || "";
    rendered = text;
  }
  function button(label) {
    $(".verb").textContent = label;
    play.setAttribute("aria-label", label + " demo");
    $(".console").classList.toggle("running", mode === "playing");
    lines.style.animationPlayState = mode === "paused" ? "paused" : "running";
  }
  function paint() {
    const visible = elapsed >= 300 && elapsed < release && mode !== "canceled";
    pulse.classList.toggle("gone", !visible);
    if (!visible && document.activeElement === cancel) play.focus({ preventScroll: true });
    pulse.inert = !visible;
    const progress = Math.min(1, elapsed / release);
    if (!still.matches || mode !== "playing" || elapsed === 0) {
      $(".track").style.setProperty("--remaining", 100 - 100 * progress + "%");
    }
    if (elapsed < 300 && !pulse.classList.contains("compact")) {
      lines.replaceChildren();
      pulse.classList.remove("long");
      pulse.classList.add("compact");
      previousLine = rendered = "";
    }
    if (visible) {
      showWords();
      const at = Math.round(progress * (samples.length - 1));
      bars.forEach((bar, i) => {
        const level = still.matches ? [0.3, 0.62, 1, 0.5, 0.3][i] : samples[Math.max(0, at + i - 4)];
        bar.style.height = 4.1 + 17.5 * level + "px";
      });
      const clock = "0:0" + Math.floor(elapsed / 1000);
      if ($(".timer").textContent !== clock) $(".timer").textContent = clock;
    }
    if (elapsed >= finish && mode === "playing") {
      mode = "done";
      const app = apps[selected];
      app.querySelector(".target").textContent = examples[selected].map(([, word]) => word).join(" ");
      app.classList.add("delivered");
      $(".track").style.setProperty("--remaining", "0%");
      button("Replay");
      $(".state").textContent = [
        "Inserted at the prompt",
        "Inserted in the comment",
        "Inserted in the draft",
      ][selected];
    }
  }
  function advance(now) {
    // Even a delayed animation frame must leave time for the pill to fade before insertion.
    if (elapsed < release && now - start >= release) start = now - release;
    elapsed = Math.min(finish, Math.max(0, now - start));
    paint();
    if (mode === "playing") frame = requestAnimationFrame(advance);
  }
  function run(resume = false) {
    cancelAnimationFrame(frame);
    if (!resume) {
      elapsed = 0;
      for (const app of apps) {
        app.querySelector(".target").textContent = "";
        app.classList.remove("delivered");
      }
    }
    mode = "playing";
    button("Pause");
    $(".state").textContent = "Previewing speech";
    start = performance.now() - elapsed;
    advance(start + elapsed);
  }
  function pause() {
    cancelAnimationFrame(frame);
    mode = "paused";
    button("Resume");
    $(".state").textContent = "Paused";
  }
  function stop() {
    cancelAnimationFrame(frame);
    mode = "canceled";
    elapsed = 0;
    paint();
    button("Replay");
    $(".state").textContent = "Canceled";
  }
  play.onclick = () => (mode === "playing" ? pause() : run(mode === "paused"));
  cancel.onclick = stop;
  $(".console").addEventListener("keydown", (e) => {
    if (e.key === "Escape" && ["playing", "paused", "ready"].includes(mode)) stop();
  });
  tabs.forEach((tab, i) => {
    tab.onclick = () => {
      selected = i;
      tabs.forEach((item, j) => item.setAttribute("aria-pressed", i === j));
      apps.forEach((app, j) => (app.hidden = i !== j));
      waveform();
      run();
    };
  });
  document.addEventListener("visibilitychange", () => {
    if (document.hidden && mode === "playing") pause();
  });
  // Show a still frame of the complete preview until the visitor starts playback.
  demo.hidden = false;
  waveform();
  elapsed = examples[selected].at(-1)[0] + 50;
  measure();
  paint();
  $(".state").textContent = "Live preview → Insert at cursor";
  new ResizeObserver(measure).observe($(".dock"));
  document.fonts.ready.then(measure);
})();
