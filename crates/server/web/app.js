const audio = document.querySelector("#audio");
const list = document.querySelector("#track-list");
const playButton = document.querySelector("#play");
const status = document.querySelector("#playback-status");
const repeatMode = document.querySelector("#repeat-mode");
const cycleInput = document.querySelector("#cycles");
const cycleRow = document.querySelector("#cycles-row");
const progress = document.querySelector("#progress");
const tracks = [];
let current = -1;
let wasm;
let remainingCycles = 0;
let timerHandle;

const savedTrack = localStorage.getItem("isha-chants:last-track");
const savedMode = localStorage.getItem("isha-chants:repeat-mode");
if (["once", "forever", "cycles"].includes(savedMode)) repeatMode.value = savedMode;
cycleRow.classList.toggle("hidden", repeatMode.value !== "cycles");

function say(message) { status.textContent = message; }
function durationLabel(ms) {
  const total = Math.max(0, Math.floor((ms || 0) / 1000));
  return `${Math.floor(total / 60)}:${String(total % 60).padStart(2, "0")}`;
}
function updateButtons() {
  playButton.disabled = current < 0;
  document.querySelector("#play-glyph").textContent = audio.paused ? "▶" : "Ⅱ";
  playButton.setAttribute("aria-label", audio.paused ? "Play" : "Pause");
}
function selected() { return tracks[current]; }
function renderList() {
  list.replaceChildren();
  for (const [index, track] of tracks.entries()) {
    const button = document.createElement("button");
    button.className = "track-row";
    button.type = "button";
    button.setAttribute("aria-current", String(index === current));
    button.setAttribute("aria-label", `Play ${track.title}`);
    const number = document.createElement("span");
    number.className = "track-number";
    number.textContent = String(index + 1).padStart(2, "0");
    const title = document.createElement("span");
    title.className = "track-name";
    title.append(document.createTextNode(track.title));
    const sub = document.createElement("span");
    sub.className = "track-sub";
    sub.textContent = `${track.version} · ${track.album}`;
    title.append(sub);
    const time = document.createElement("span");
    time.className = "track-time";
    time.textContent = durationLabel(track.durationMs);
    button.append(number, title, time);
    button.addEventListener("click", () => choose(index, true));
    list.append(button);
  }
}
function setMediaSession(track) {
  if (!("mediaSession" in navigator) || !track) return;
  navigator.mediaSession.metadata = new MediaMetadata({
    title: track.title,
    artist: "Sounds of Isha",
    album: track.album,
  });
  const actions = {
    play: () => audio.play(),
    pause: () => audio.pause(),
    previoustrack: previous,
    nexttrack: next,
    seekto: (event) => { if (event.seekTime != null) audio.currentTime = event.seekTime; },
  };
  for (const [action, handler] of Object.entries(actions)) {
    try { navigator.mediaSession.setActionHandler(action, handler); } catch { /* optional browser action */ }
  }
}
function choose(index, start = false) {
  if (!tracks[index]) return;
  current = index;
  const track = selected();
  audio.pause();
  audio.src = track.audioUrl;
  audio.load();
  document.querySelector("#now-title").textContent = track.title;
  document.querySelector("#now-album").textContent = `${track.album} · ${track.version}`;
  document.querySelector("#chant-detail").textContent = track.description;
  document.querySelector("#official-detail-link").href = track.sourceUrl;
  const download = document.querySelector("#download-track");
  download.href = track.downloadUrl;
  download.hidden = !track.downloadUrl;
  localStorage.setItem("isha-chants:last-track", track.id);
  remainingCycles = Number(cycleInput.value);
  renderList();
  setMediaSession(track);
  updateButtons();
  if (start) play();
  else say(`Selected ${track.title}. Press play when ready.`);
}
async function play() {
  if (current < 0) return;
  if (!audio.src) choose(current, false);
  try {
    await audio.play();
    say(repeatMode.value === "cycles" ? `${remainingCycles} cycles remaining.` : "Playing quietly.");
  } catch {
    say("Playback could not start. Check the connection and try again.");
  }
  updateButtons();
}
function previous() { if (tracks.length) choose((current - 1 + tracks.length) % tracks.length, true); }
function next() { if (tracks.length) choose((current + 1) % tracks.length, true); }
function setRepeatMode() {
  localStorage.setItem("isha-chants:repeat-mode", repeatMode.value);
  cycleRow.classList.toggle("hidden", repeatMode.value !== "cycles");
  remainingCycles = Number(cycleInput.value);
}
function setTimer(minutes) {
  clearTimeout(timerHandle);
  if (!minutes) { say(audio.paused ? "Sleep timer off." : "Playing quietly."); return; }
  timerHandle = setTimeout(() => {
    audio.pause();
    audio.currentTime = 0;
    say("Sleep timer ended. Playback has stopped.");
    updateButtons();
  }, Number(minutes) * 60_000);
  say(`Sleep timer set for ${minutes} minutes.`);
}
async function load() {
  try {
    const wasmResponse = await fetch("/assets/playback.wasm");
    if (!wasmResponse.ok) throw new Error("WASM unavailable");
    const result = WebAssembly.instantiateStreaming
      ? await WebAssembly.instantiateStreaming(wasmResponse, {})
      : await WebAssembly.instantiate(await wasmResponse.arrayBuffer(), {});
    const { instance } = result;
    wasm = instance.exports;
  } catch {
    say("The playback component did not load. Refresh this page to try again.");
    return;
  }
  try {
    const response = await fetch("/web/catalog", { credentials: "same-origin" });
    if (response.status === 401) throw new Error("Sign in to use this private player.");
    if (!response.ok) throw new Error("This private player is not enabled on the server yet.");
    const catalog = await response.json();
    tracks.push(...catalog);
    const albums = [...new Set(tracks.map((track) => track.album))];
    const albumSelect = document.querySelector("#album-select");
    albumSelect.replaceChildren(...albums.map((album) => new Option(album, album)));
    albumSelect.disabled = albums.length < 2;
    if (!tracks.length) throw new Error("No recordings are available yet.");
    list.querySelector(".loading")?.remove();
    renderList();
    const restored = tracks.findIndex((track) => track.id === savedTrack);
    choose(restored >= 0 ? restored : 0, false);
  } catch (error) {
    list.innerHTML = "";
    const message = document.createElement("p");
    message.className = "loading";
    message.textContent = error.message;
    list.append(message);
    say(error.message);
  }
}

playButton.addEventListener("click", () => audio.paused ? play() : audio.pause());
document.querySelector("#previous").addEventListener("click", previous);
document.querySelector("#next").addEventListener("click", next);
repeatMode.addEventListener("change", setRepeatMode);
cycleInput.addEventListener("change", () => {
  cycleInput.value = String(Math.min(108, Math.max(2, Number(cycleInput.value) || 2)));
  remainingCycles = Number(cycleInput.value);
});
document.querySelector("#sleep-timer").addEventListener("change", (event) => setTimer(event.target.value));
audio.addEventListener("play", updateButtons);
audio.addEventListener("pause", updateButtons);
audio.addEventListener("loadedmetadata", () => {
  document.querySelector("#duration").textContent = durationLabel(audio.duration * 1000);
});
audio.addEventListener("timeupdate", () => {
  document.querySelector("#elapsed").textContent = durationLabel(audio.currentTime * 1000);
  if (Number.isFinite(audio.duration) && audio.duration > 0) {
    progress.value = String(Math.round(audio.currentTime / audio.duration * 1000));
    if ("mediaSession" in navigator && navigator.mediaSession.setPositionState) {
      navigator.mediaSession.setPositionState({ duration: audio.duration, playbackRate: audio.playbackRate, position: audio.currentTime });
    }
  }
});
progress.addEventListener("input", () => {
  if (Number.isFinite(audio.duration)) audio.currentTime = Number(progress.value) / 1000 * audio.duration;
});
audio.addEventListener("ended", async () => {
  const mode = repeatMode.value === "forever" ? 1 : repeatMode.value === "cycles" ? 2 : 0;
  if (wasm?.should_repeat(mode, remainingCycles)) {
    if (mode === 2) remainingCycles -= 1;
    audio.currentTime = 0;
    await play();
    if (mode === 2) say(`${remainingCycles} cycles remaining.`);
  } else {
    say("Chant finished.");
    updateButtons();
  }
});
audio.addEventListener("error", () => say("This recording could not be loaded. Check the connection and try again."));
load();
