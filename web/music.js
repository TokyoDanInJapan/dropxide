// Music: a list of files to play, or sound from outside the page.
import { onLanguage, t } from "./language.js";
import { $, icon, save, settings, status, withoutExtension } from "./page.js";

const left = new Float32Array(1024);
const right = new Float32Array(1024);
const none = new Float32Array(0); // makes the player use its test signal
const tracks = []; // { name, file, bad, row }
let current; // the track that is playing or paused
let audio; // { context, element, volume, stereo, analysers }
let live; // { stream, source, name } while listening to sound from outside the page

function openAudio() {
  if (!audio) {
    const context = new AudioContext();
    const element = new Audio();
    // the page's own volume comes after the analysers, so quiet music still moves the picture
    const volume = new GainNode(context, { gain: settings.volume });
    const source = context.createMediaElementSource(element);
    const splitter = context.createChannelSplitter(2);
    // a mono sound would otherwise leave the right channel silent
    const stereo = new GainNode(context, { channelCount: 2, channelCountMode: "explicit" });
    source.connect(volume).connect(context.destination);
    source.connect(stereo).connect(splitter);
    const analysers = [0, 1].map((channel) => {
      const node = new AnalyserNode(context, { fftSize: 1024 });
      splitter.connect(node, channel);
      return node;
    });
    audio = { context, element, volume, stereo, analysers };
    element.addEventListener("ended", () => skip(1));
    for (const event of ["play", "pause", "emptied"]) element.addEventListener(event, update);
    for (const event of ["timeupdate", "durationchange"]) element.addEventListener(event, updateTime);
  }
  // not awaited: the browser can hold this back until the next click
  audio.context.resume();
}

// The latest sound, or empty arrays if the page has none.
export function samples() {
  if (!live && !current) return [none, none];
  audio.analysers[0].getFloatTimeDomainData(left);
  audio.analysers[1].getFloatTimeDomainData(right);
  return [left, right];
}

const isPlaying = () => Boolean(audio && current && !audio.element.paused);

function clock(seconds) {
  if (!Number.isFinite(seconds)) return "0:00";
  const s = Math.floor(seconds);
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

function updateTime() {
  const { currentTime, duration } = audio.element;
  const known = Number.isFinite(duration);
  $("seek").disabled = !known;
  $("seek").max = known ? duration : 1;
  $("seek").value = known ? currentTime : 0;
  $("time").textContent = `${clock(currentTime)} / ${clock(duration)}`;
  $("seek").setAttribute("aria-valuetext", t("{0} of {1}", clock(currentTime), clock(duration)));
}

let marked; // the track that the list shows as current

function setBad(track, bad) {
  track.bad = bad;
  track.row.classList.toggle("bad", bad);
  describe(track);
}

function describe({ row, bad, name }) {
  const [choose, remove] = row.children;
  choose.title = bad ? t("This browser cannot play this file") : name;
  remove.title = t("Remove from the list");
  remove.setAttribute("aria-label", t("Remove {0}", name));
}

// Makes the bar and the list agree with what is playing.
function update() {
  const playing = isPlaying();
  $("no-music").hidden = Boolean(live || current);
  $("track").hidden = Boolean(live) || !current;
  $("live").hidden = !live;
  $("play").querySelector("use").setAttribute("href", playing ? "#i-pause" : "#i-play");
  $("play").setAttribute("aria-label", playing ? t("Pause") : t("Play"));
  $("play").title = playing ? t("Pause (Space)") : t("Play (Space)");
  $("previous-track").disabled = $("next-track").disabled = tracks.length < 2;
  $("track-name").textContent = $("track-name").title = current?.name ?? "";
  $("live-name").textContent = live ? t("Listening to {0}", live.shared ? t("shared sound") : live.name) : "";
  $("empty-list").hidden = tracks.length > 0;
  $("list-tools").hidden = !tracks.length;
  $("count").textContent = tracks.length === 1 ? t("{0} track", 1) : t("{0} tracks", tracks.length);
  const now = live ? undefined : current;
  if (now !== marked) {
    marked?.row.firstChild.removeAttribute("aria-current");
    now?.row.firstChild.setAttribute("aria-current", "true");
    marked = now;
  }
  if (navigator.mediaSession) {
    navigator.mediaSession.metadata = current && !live ? new MediaMetadata({ title: current.name }) : null;
    navigator.mediaSession.playbackState = playing ? "playing" : current ? "paused" : "none";
  }
}

function addRow(track) {
  const row = track.row = document.createElement("li");
  const choose = document.createElement("button");
  choose.className = "name";
  choose.textContent = track.name;
  choose.addEventListener("click", () => {
    setBad(track, false);
    play(track);
  });
  const remove = document.createElement("button");
  remove.className = "icon";
  remove.append(icon("close"));
  remove.addEventListener("click", () => removeTrack(track));
  row.append(choose, remove);
  describe(track);
  $("tracks").append(row);
}

function removeTrack(track) {
  const at = tracks.indexOf(track);
  const playing = isPlaying();
  tracks.splice(at, 1);
  track.row.remove();
  if (track === current) {
    const next = tracks[at] ?? tracks[0];
    if (playing && next) play(next);
    else unload();
  }
  update();
  ($("tracks").children[Math.min(at, tracks.length - 1)]?.lastChild ?? $("music")).focus();
}

function unload() {
  current = undefined;
  if (!audio) return;
  audio.element.pause();
  URL.revokeObjectURL(audio.element.src);
  audio.element.removeAttribute("src");
  audio.element.load();
}

async function play(track) {
  openAudio();
  stopListening();
  if (track !== current) {
    URL.revokeObjectURL(audio.element.src);
    audio.element.src = URL.createObjectURL(track.file);
    current = track;
  }
  update();
  try {
    await audio.element.play();
  } catch (e) {
    // another track or a pause came first
    if (e.name === "AbortError" || track !== current) return;
    if (e.name === "NotAllowedError") {
      status(t("Press play to start the music."));
    } else {
      setBad(track, true);
      status(t("This browser cannot play {0}.", track.file.name));
      if (tracks.some((t) => !t.bad)) skip(1);
      else unload();
    }
    update();
  }
}

export function toggle() {
  if (isPlaying()) audio.element.pause();
  else if (current || tracks.length) play(current ?? tracks[0]);
}

function skip(step) {
  const good = tracks.filter((t) => !t.bad || t === current);
  if (!good.length) return;
  const at = good.indexOf(current);
  let next = (at + step + good.length) % good.length;
  if (settings.shuffle && step > 0 && good.length > 1) {
    next = (at + 1 + Math.floor(Math.random() * (good.length - 1))) % good.length;
  }
  if (good[next] === current) audio.element.currentTime = 0;
  play(good[next]);
}

// Adds files to the list, and plays the first of them unless a track is already playing.
export function addMusic(files) {
  if (!files.length) return;
  const added = files.map((file) => ({ name: withoutExtension(file.name), file }));
  tracks.push(...added);
  added.forEach(addRow);
  if (isPlaying()) status(added.length === 1 ? t("Added {0}", added[0].name) : t("Added {0} tracks", added.length));
  else play(added[0]);
  update();
}

function stopListening() {
  if (!live) return;
  live.source.disconnect();
  for (const track of live.stream.getTracks()) track.stop();
  live = undefined;
  $("choose").hidden = true;
  update();
}

async function listen(ask, shared = false) {
  try {
    const stream = await ask(navigator.mediaDevices);
    // sharing always includes a picture, which this page does not need
    for (const track of stream.getVideoTracks()) track.stop();
    const [track] = stream.getAudioTracks();
    if (!track) {
      throw new Error(t("no sound was shared. Choose a tab, or a screen if your system allows it, and turn on its sound"));
    }
    openAudio();
    stopListening();
    audio.element.pause();
    // not connected to the speakers, where it is already playing
    const source = audio.context.createMediaStreamSource(new MediaStream([track]));
    source.connect(audio.stereo);
    live = { stream, source, shared, name: track.label };
    track.addEventListener("ended", () => {
      if (live?.stream !== stream) return;
      stopListening();
      status(t("The sound has stopped being shared."));
    });
    update();
    return track;
  } catch (e) {
    status(e.name === "NotAllowedError" ? t("Not listening: permission was not given.") : t("Cannot listen: {0}", e.message));
  }
}

// what browsers do to make speech clearer spoils music
const raw = { echoCancellation: false, noiseSuppression: false, autoGainControl: false };

export function share() {
  // Chromium would otherwise switch to the shared tab, which pauses this one
  const controller = globalThis.CaptureController && new CaptureController();
  for (const behaviour of ["focus-capturing-application", "no-focus-change"]) {
    try {
      controller?.setFocusBehavior(behaviour);
      break;
    } catch {
      // older versions know only the second name
    }
  }
  return listen((devices) => devices.getDisplayMedia({
    video: true,
    audio: raw,
    systemAudio: "include",
    windowAudio: "system",
    selfBrowserSurface: "exclude",
    ...(controller && { controller }),
  }), true);
}

export async function useInput(id) {
  const device = id ? { deviceId: { exact: id } } : {};
  const track = await listen((devices) => devices.getUserMedia({ audio: { ...raw, channelCount: 2, ...device } }));
  if (!track) return;
  // browsers give the names only after permission
  const inputs = (await navigator.mediaDevices.enumerateDevices()).filter((d) => d.kind === "audioinput");
  $("inputs").replaceChildren(...inputs.map((d) => new Option(d.label, d.deviceId)));
  $("inputs").value = track.getSettings().deviceId;
  $("choose").hidden = !live || inputs.length < 2;
}

// Browsers on phones cannot share a tab or the device's own sound.
if (!navigator.mediaDevices?.getDisplayMedia) $("share").hidden = $("start-share").hidden = true;
if (!navigator.mediaDevices?.getUserMedia) $("input").hidden = $("start-input").hidden = true;

$("play").addEventListener("click", toggle);
$("previous-track").addEventListener("click", () => {
  // as on most players: back to the start of the track first
  if (audio.element.currentTime > 3) audio.element.currentTime = 0;
  else skip(-1);
});
$("next-track").addEventListener("click", () => skip(1));
$("seek").addEventListener("input", (e) => { audio.element.currentTime = e.target.value; });
$("volume").value = settings.volume;
$("volume").addEventListener("input", (e) => {
  save({ volume: Number(e.target.value) });
  if (audio) audio.volume.gain.value = settings.volume;
});
$("shuffle").checked = settings.shuffle;
$("shuffle").addEventListener("change", (e) => save({ shuffle: e.target.checked }));
$("clear").addEventListener("click", () => {
  unload();
  tracks.length = 0;
  $("tracks").replaceChildren();
  update();
  $("music").focus();
});
$("share").addEventListener("click", share);
$("input").addEventListener("click", () => useInput());
$("inputs").addEventListener("change", (e) => useInput(e.target.value));
$("stop").addEventListener("click", stopListening);
for (const [action, handler] of [["play", toggle], ["pause", toggle], ["previoustrack", () => skip(-1)], ["nexttrack", () => skip(1)]]) {
  navigator.mediaSession?.setActionHandler(action, handler);
}
onLanguage(() => {
  tracks.forEach(describe);
  update();
  if (audio) updateTime();
});
