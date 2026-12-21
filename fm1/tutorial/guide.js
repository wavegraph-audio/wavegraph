// The page and its diagrams also work without scripting. The URL carries the
// reader's choice so a link to a particular lesson keeps its comparison notes.
const audience = document.querySelector("#audience");
const from = new URLSearchParams(location.search).get("from");
const orientations = {
  new: "Start with PLAY. Count the keys from the left.",
  shrub: "Used to SEQ + HOME? On WaveGraph, start with SEQ alone.",
  jiant: "Used to ALGORITHM for tracks? Turn PRESETS for channels.",
};

function showTips(choice) {
  const message = document.querySelector(".orientation");
  message.textContent = orientations[choice];
  message.hidden = choice === "new";
  document.querySelectorAll("[data-tip]").forEach(tip => {
    tip.hidden = tip.dataset.tip !== choice;
  });
  const compare = { shrub: 1, jiant: 2, new: 3 }[choice];
  for (const row of document.querySelector(".map").rows) {
    for (const cell of row.cells) cell.classList.toggle("match", cell.cellIndex === compare);
  }
}

const choices = Array.from(audience.querySelectorAll("input"));
const initial = choices.find(input => input.value === from) || choices[0];
initial.checked = true;
showTips(initial.value);
audience.hidden = false;
audience.addEventListener("change", event => {
  const choice = event.target.value;
  showTips(choice);
  if (location.protocol === "file:") return;
  const url = new URL(location.href);
  if (choice === "new") url.searchParams.delete("from");
  else url.searchParams.set("from", choice);
  history.replaceState(null, "", url);
});

const chapters = Array.from(document.querySelectorAll(".lesson"));
const links = document.querySelectorAll(".contents a");
function markLesson() {
  const index = chapters.filter(section => section.getBoundingClientRect().top <= 100).length - 1;
  const atEnd = window.innerHeight + scrollY >= document.documentElement.scrollHeight - 1;
  links.forEach((link, i) => {
    if (i === (atEnd ? chapters.length - 1 : Math.max(0, index))) {
      link.setAttribute("aria-current", "location");
    } else {
      link.removeAttribute("aria-current");
    }
  });
}
markLesson();
window.addEventListener("scroll", markLesson, { passive: true });
window.addEventListener("resize", markLesson);

const printGuide = document.querySelector("#print");
printGuide.hidden = false;
printGuide.addEventListener("click", () => window.print());
const bonus = document.querySelector("details");
let wasOpen;
window.addEventListener("beforeprint", () => {
  wasOpen = bonus.open;
  bonus.open = true;
});
window.addEventListener("afterprint", () => { bonus.open = wasOpen; });

// One bar at the same tempo as the factory arrangement. Number steps from
// one throughout so the exercise and the numbered steps agree.
const bar = [
  { name: "Kick", sound: "audio/kick.wav", goal: [1, 5, 9, 13] },
  { name: "Snare", sound: "audio/snare.wav", goal: [5, 13] },
  { name: "Closed hat", sound: "audio/hat.wav", goal: [3, 7, 11, 15] },
];
const lanes = document.querySelector("#lanes");
const keys = document.querySelector("#keys");
const play = document.querySelector("#play");
const progress = document.querySelector("#progress");
let selected = bar[0];

function update() {
  for (const drum of bar) {
    drum.button.setAttribute("aria-pressed", drum === selected);
    drum.button.textContent = drum.name + " · " + drum.hits.size;
  }
  Array.from(keys.children).forEach((key, i) => {
    key.setAttribute("aria-pressed", selected.hits.has(i + 1));
    key.setAttribute("aria-label", selected.name + ", step " + (i + 1));
  });
  const complete = bar.every(drum =>
    drum.goal.length === drum.hits.size && drum.goal.every(step => drum.hits.has(step))
  );
  progress.textContent = complete
    ? "All ten hits match. Try removing the hat at step 7 for one bar."
    : selected.name + " target · " + selected.goal.join(", ") + ". Pick a drum and tap the steps.";
}

for (const drum of bar) {
  drum.hits = new Set(drum.goal);
  drum.button = document.createElement("button");
  drum.button.type = "button";
  lanes.append(drum.button);
  drum.button.addEventListener("click", () => {
    selected = drum;
    update();
    preview(drum);
  });
}
for (let step = 1; step <= 16; step++) {
  const key = document.createElement("button");
  key.type = "button";
  key.textContent = step;
  keys.append(key);
  key.addEventListener("click", () => {
    if (selected.hits.has(step)) selected.hits.delete(step);
    else {
      selected.hits.add(step);
      preview(selected);
    }
    update();
  });
}
document.querySelector("#empty").addEventListener("click", () => {
  for (const drum of bar) drum.hits.clear();
  selected = bar[0];
  update();
});
document.querySelector("#example").addEventListener("click", () => {
  for (const drum of bar) drum.hits = new Set(drum.goal);
  update();
});

// Let the audio clock determine the groove. A short lookahead gives the
// browser time to queue each strike without delaying edits for a whole bar.
const secondsPerStep = 60 / 122 / 4;
let context;
let sounds;
let bus;
let timer;
let firstBeat;
let nextStep = 0;
const recordings = document.querySelectorAll(".listen audio");
const voices = new Set();

async function prepareAudio() {
  recordings.forEach(audio => audio.pause());
  context ??= new AudioContext();
  await context.resume();
  if (!bus) {
    bus = context.createGain();
    bus.gain.value = 0.68;
    bus.connect(context.destination);
  }
  sounds ??= Promise.all(bar.map(async drum => {
    const response = await fetch(drum.sound);
    if (!response.ok) throw new Error(drum.name);
    drum.buffer = await context.decodeAudioData(await response.arrayBuffer());
  }));
  await sounds;
}

function hit(drum, time) {
  const source = context.createBufferSource();
  source.buffer = drum.buffer;
  source.connect(bus);
  if (drum.last) drum.last.stop(time);
  drum.last = source;
  voices.add(source);
  source.onended = () => {
    voices.delete(source);
    if (drum.last === source) drum.last = null;
  };
  source.start(time);
}

function silence() {
  for (const source of voices) source.stop();
  voices.clear();
  for (const drum of bar) drum.last = null;
}

function stop() {
  clearInterval(timer);
  timer = undefined;
  silence();
  play.classList.remove("playing");
  play.querySelector("b").textContent = "Play";
  for (const key of keys.children) key.classList.remove("current");
}

function failed() {
  stop();
  sounds = undefined;
  progress.textContent = "Sound unavailable. Try Play again or follow the steps on your FM-1.";
}

async function preview(drum) {
  if (timer || play.disabled) return;
  try {
    await prepareAudio();
    if (!timer && !play.disabled && !document.hidden) hit(drum, context.currentTime);
  } catch {
    failed();
  }
}

function schedule() {
  const now = context.currentTime;
  const elapsed = Math.floor((now - firstBeat) / secondsPerStep);
  // Skip missed steps after a stall instead of replaying a burst of late hits.
  nextStep = Math.max(nextStep, elapsed);
  while (firstBeat + nextStep * secondsPerStep < now + 0.08) {
    const at = firstBeat + nextStep * secondsPerStep;
    for (const drum of bar) {
      if (drum.hits.has(nextStep % 16 + 1)) hit(drum, at);
    }
    nextStep++;
  }
  Array.from(keys.children).forEach((key, i) => key.classList.toggle("current", i === elapsed % 16));
}

play.addEventListener("click", async () => {
  if (timer) return stop();
  play.disabled = true;
  try {
    await prepareAudio();
    if (document.hidden || Array.from(recordings).some(audio => !audio.paused)) return;
    silence();
    firstBeat = context.currentTime + 0.025;
    nextStep = 0;
    play.classList.add("playing");
    play.querySelector("b").textContent = "Stop";
    schedule();
    timer = setInterval(schedule, 25);
  } catch {
    failed();
  } finally {
    play.disabled = false;
  }
});

for (const clip of recordings) {
  clip.addEventListener("play", () => {
    stop();
    recordings.forEach(audio => { if (audio !== clip) audio.pause(); });
  });
}
document.addEventListener("visibilitychange", () => {
  if (document.hidden) {
    stop();
    recordings.forEach(audio => audio.pause());
  }
});
update();
document.querySelector(".practice").hidden = false;
document.querySelector(".score").classList.add("print-only");
