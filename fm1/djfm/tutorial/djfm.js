// The printed guide and the script-free page include both sets of tips.
const picker = document.querySelector("#tips");
const choices = Array.from(picker.querySelectorAll("input"));

function selectTips(value) {
  const selected = choices.find(input => input.value === value) || choices[0];
  selected.checked = true;
  for (const tip of document.querySelectorAll("[data-tip]")) {
    tip.hidden = tip.dataset.tip !== selected.value;
  }
}

selectTips(new URLSearchParams(location.search).get("tips"));
picker.hidden = false;
picker.addEventListener("change", event => {
  const value = event.target.value;
  selectTips(value);
  if (location.protocol === "file:") return;
  const url = new URL(location.href);
  url.searchParams.set("tips", value);
  history.replaceState(null, "", url);
});

const printButton = document.querySelector("#print");
printButton.hidden = false;
printButton.addEventListener("click", () => window.print());

// One bar of metronome clicks. The records run at the same 120 BPM.
// A 4% bend held for 250 ms moves the next beat by 0.04 * 250 = 10 ms.
// A positive gap means B arrives late. Pushing B reduces that gap.
const beatMs = 500;
const stepMs = 10;
const limit = 150;
let gap = 60;
let audio;
let bar;
const hear = document.querySelector("#hear");
const drag = document.querySelector("#drag");
const push = document.querySelector("#push");
const statusLine = document.querySelector("#audio-status");

const blind = document.querySelector("#blind");
function showTiming() {
  document.querySelector(".beats").hidden = blind.checked;
  document.querySelector("#result").hidden = blind.checked;
}
blind.addEventListener("change", showTiming);
showTiming();

function stopBar() {
  // Disconnect the scheduled clicks to avoid a stale comparison
  // when the listener changes the gap or starts over.
  if (bar) bar.disconnect();
  bar = null;
}

function showGap(value) {
  stopBar();
  gap = Math.max(-limit, Math.min(limit, value));
  const direction = gap < 0 ? "early" : "late";
  document.querySelector("#result").textContent = gap === 0
    ? "Together. Both clicks land on the same beat."
    : "B is " + Math.abs(gap) + " ms " + direction + ".";
  // Four equal columns span the bar. Keep each mark in its own column.
  const shift = 100 * gap / (4 * beatMs);
  document.querySelector("#offset").style.transform = "translateX(" + shift + "%)";
  drag.disabled = gap === limit;
  push.disabled = gap === -limit;
}

function clickAt(time, frequency) {
  const tick = audio.createOscillator();
  const envelope = audio.createGain();
  tick.frequency.value = frequency;
  envelope.gain.setValueAtTime(0, time);
  envelope.gain.linearRampToValueAtTime(0.12, time + 0.001);
  envelope.gain.exponentialRampToValueAtTime(0.0001, time + 0.027);
  tick.connect(envelope).connect(bar);
  tick.start(time);
  tick.stop(time + 0.03);
}

hear.addEventListener("click", async () => {
  hear.disabled = true;
  try {
    audio ??= new AudioContext();
    await audio.resume();
    stopBar();
    bar = audio.createGain();
    bar.connect(audio.destination);
    // Leave enough lead time for the earliest possible B click.
    const start = audio.currentTime + (limit + 40) / 1000;
    for (let beat = 0; beat < 4; beat++) {
      const time = start + beat * beatMs / 1000;
      clickAt(time, 440);
      clickAt(time + gap / 1000, 1320);
    }
    statusLine.textContent = "";
  } catch {
    stopBar();
    blind.checked = false;
    showTiming();
    statusLine.textContent = "Audio unavailable. Line up the two rows of marks by eye.";
  } finally {
    hear.disabled = false;
  }
});

drag.addEventListener("click", () => showGap(gap + stepMs));
push.addEventListener("click", () => showGap(gap - stepMs));
document.querySelector("#again").addEventListener("click", () => {
  const size = (3 + Math.floor(Math.random() * 10)) * stepMs;
  const early = blind.checked ? Math.random() < 0.5 : gap > 0;
  showGap(early ? -size : size);
});
window.addEventListener("pagehide", stopBar);
showGap(gap);
document.querySelector(".practice").hidden = false;
