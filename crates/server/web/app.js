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
let localDb;

const savedTrack = localStorage.getItem("isha-chants:last-track");
const savedMode = localStorage.getItem("isha-chants:repeat-mode");
if (["once", "forever", "cycles"].includes(savedMode)) repeatMode.value = savedMode;
cycleRow.classList.toggle("hidden", repeatMode.value !== "cycles");

function say(message) { status.textContent = message; }
function openLocalDb() {
  return new Promise((resolve, reject) => {
    const request = indexedDB.open("personal-chants", 1);
    request.onupgradeneeded = () => request.result.createObjectStore("recordings", { keyPath: "id" });
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
}
function localEntries(mode, action) {
  return new Promise((resolve, reject) => {
    const transaction = localDb.transaction("recordings", mode);
    const request = action(transaction.objectStore("recordings"));
    transaction.oncomplete = () => resolve(request?.result);
    transaction.onerror = () => reject(transaction.error);
    transaction.onabort = () => reject(transaction.error);
  });
}
function makeLocalTrack(entry) {
  const title = entry.name.replace(/\.(mp3|m4a|aac)$/i, "").replace(/[._-]+/g, " ").trim();
  return {
    id: entry.id,
    title: title || entry.name,
    version: "Personal file",
    album: "On this device",
    durationMs: 0,
    description: "Your recording is stored in this browser and is not uploaded to the server.",
    audioUrl: URL.createObjectURL(entry.file),
    local: true,
  };
}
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
    artist: track.local ? "Personal library" : "Sounds of Isha",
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
  document.querySelector("#chant-detail").textContent = track.description || "Your recording, played locally in this browser.";
  const detailLink = document.querySelector("#official-detail-link");
  detailLink.hidden = !track.sourceUrl;
  if (track.sourceUrl) detailLink.href = track.sourceUrl;
  const download = document.querySelector("#download-track");
  download.href = track.downloadUrl || "#";
  download.hidden = !track.downloadUrl || track.local;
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
    localDb = await openLocalDb();
  } catch {
    say("Browser storage is unavailable. You can still listen to hosted recordings.");
  }
  try {
    const wasmResponse = await fetch("/assets/playback.wasm");
    if (!wasmResponse.ok) throw new Error("WASM unavailable");
    const result = WebAssembly.instantiateStreaming
      ? await WebAssembly.instantiateStreaming(wasmResponse, {})
      : await WebAssembly.instantiate(await wasmResponse.arrayBuffer(), {});
    const { instance } = result;
    wasm = instance.exports;
  } catch {
    say("Repeat controls could not load. Audio playback is still available.");
  }
  try {
    const response = await fetch("/web/catalog", { credentials: "same-origin" });
    if (response.status === 401) throw new Error("Hosted recordings require the host's sign-in. Add your own files below to listen privately in this browser.");
    if (!response.ok) throw new Error("This private player is not enabled on the server yet.");
    const catalog = await response.json();
    tracks.push(...catalog);
  } catch (error) {
    say(error.message);
  }
  if (localDb) {
    try {
      const entries = await localEntries("readonly", (store) => store.getAll());
      tracks.push(...entries.map(makeLocalTrack));
      document.querySelector("#clear-local").hidden = entries.length === 0;
    } catch {
      say("Could not read the browser's personal library.");
    }
  }
  const albums = [...new Set(tracks.filter((track) => !track.local).map((track) => track.album))];
  const albumSelect = document.querySelector("#album-select");
  albumSelect.replaceChildren(...albums.map((album) => new Option(album, album)));
  albumSelect.disabled = albums.length < 2;
  list.querySelector(".loading")?.remove();
  if (!tracks.length) {
    const message = document.createElement("p");
    message.className = "loading";
    message.textContent = "No hosted recordings yet. Add audio files from this device to begin.";
    list.append(message);
    return;
  }
  renderList();
  const restored = tracks.findIndex((track) => track.id === savedTrack);
  choose(restored >= 0 ? restored : 0, false);
}

document.querySelector("#local-files").addEventListener("change", async (event) => {
  const files = [...event.target.files].filter((file) => file.type.startsWith("audio/") || /\.(mp3|m4a|aac)$/i.test(file.name));
  if (!files.length) return;
  const firstNewTrack = tracks.length;
  const entries = files.map((file) => ({ id: `local-${crypto.randomUUID()}`, name: file.name, file }));
  if (!localDb) {
    say("Browser storage is unavailable. Enable site storage and try again.");
    return;
  }
  try {
    for (const entry of entries) await localEntries("readwrite", (store) => store.put(entry));
  } catch {
    say("Could not save those files in this browser.");
    return;
  }
  tracks.push(...entries.map(makeLocalTrack));
  document.querySelector("#clear-local").hidden = false;
  renderList();
  const albumSelect = document.querySelector("#album-select");
  albumSelect.replaceChildren(...[...new Set(tracks.filter((track) => !track.local).map((track) => track.album))].map((album) => new Option(album, album)));
  albumSelect.disabled = albumSelect.options.length < 2;
  choose(firstNewTrack, false);
  say(`${files.length} personal recording${files.length === 1 ? "" : "s"} saved in this browser.`);
  event.target.value = "";
});

document.querySelector("#clear-local").addEventListener("click", async () => {
  if (!localDb) return;
  try {
    await localEntries("readwrite", (store) => store.clear());
    for (const track of tracks.filter((entry) => entry.local)) URL.revokeObjectURL(track.audioUrl);
    const selectedId = selected()?.id;
    for (let index = tracks.length - 1; index >= 0; index -= 1) {
      if (tracks[index].local) tracks.splice(index, 1);
    }
    document.querySelector("#clear-local").hidden = true;
    if (selectedId && !tracks.some((entry) => entry.id === selectedId)) {
      audio.pause();
      audio.removeAttribute("src");
      current = -1;
      updateButtons();
      document.querySelector("#now-title").textContent = "Select a chant";
      document.querySelector("#now-album").textContent = "Your personal collection";
      document.querySelector("#chant-detail").textContent = "Choose a recording or add audio files from this device.";
      document.querySelector("#download-track").hidden = true;
    }
    renderList();
    say("Personal recordings cleared from this browser.");
  } catch {
    say("Could not clear the browser's personal library.");
  }
});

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
  if (selected()) {
    selected().durationMs = audio.duration * 1000;
    renderList();
  }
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
