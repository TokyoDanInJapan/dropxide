import init, { Player } from "./pkg/milkdroxide_web.js";

const $ = (id) => document.getElementById(id);
const query = new URLSearchParams(location.search);
const presets = new Map();
const silent = new Float32Array(0);
const left = new Float32Array(1024);
const right = new Float32Array(1024);
let player;
let nextChange = Infinity; // seconds of playing left before the next preset
let audio; // { context, element, analysers }

function status(text) {
  $("status").textContent = text;
}

function addPreset(name, text) {
  if (!presets.has(name)) $("presets").add(new Option(name, name));
  presets.set(name, text);
}

// MilkDrop's defaults: 16 to 26 seconds each, changing faster when a person asks
const changeAfter = () => Number(query.get("every")) || 16 + Math.random() * 10;
const blend = { user: 1.7, auto: 2.7 };

function showAnother() {
  const others = [...presets.keys()].filter((name) => name !== $("presets").value);
  if (others.length) show(others[Math.floor(Math.random() * others.length)], blend.auto);
}

function show(name, seconds = blend.user) {
  $("presets").value = name;
  const seed = query.has("seed") ? Number(query.get("seed")) : Math.random() * 2 ** 32;
  player.load(presets.get(name), seed, seconds);
  nextChange = Infinity; // until it starts
}

function openAudio() {
  if (!audio) {
    const context = new AudioContext();
    const element = new Audio();
    element.loop = true;
    const source = context.createMediaElementSource(element);
    const splitter = context.createChannelSplitter(2);
    // a mono sound would otherwise leave the right channel silent
    const stereo = new GainNode(context, { channelCount: 2, channelCountMode: "explicit" });
    source.connect(context.destination);
    source.connect(stereo).connect(splitter);
    const analysers = [0, 1].map((channel) => {
      const node = new AnalyserNode(context, { fftSize: 1024 });
      splitter.connect(node, channel);
      return node;
    });
    audio = { context, element, stereo, analysers };
  }
  return audio.context.resume();
}

async function play(file) {
  await openAudio();
  stopListening();
  URL.revokeObjectURL(audio.element.src);
  audio.element.src = URL.createObjectURL(file);
  await audio.element.play();
  status(`Playing ${file.name}`);
}

let live; // { stream, source } while listening to sound from outside the page

function stopListening() {
  if (!live) return;
  live.source.disconnect();
  for (const track of live.stream.getTracks()) track.stop();
  live = undefined;
  $("stop").hidden = $("choose").hidden = true;
  offerListening();
}

// Browsers on phones cannot share a tab or the device's own sound.
function offerListening() {
  $("share").hidden = !navigator.mediaDevices?.getDisplayMedia;
  $("input").hidden = !navigator.mediaDevices?.getUserMedia;
}

async function listen(ask, name) {
  try {
    const stream = await ask(navigator.mediaDevices);
    // sharing always includes a picture, which this page does not need
    for (const track of stream.getVideoTracks()) track.stop();
    const [track] = stream.getAudioTracks();
    if (!track) {
      throw new Error("no sound was shared. Choose a tab, or a screen if your system allows it, and turn on its sound");
    }
    await openAudio();
    stopListening();
    audio.element.pause();
    // not connected to the speakers, where it is already playing
    const source = audio.context.createMediaStreamSource(new MediaStream([track]));
    source.connect(audio.stereo);
    live = { stream, source };
    track.addEventListener("ended", () => {
      if (live?.stream !== stream) return;
      stopListening();
      status("The sound has stopped being shared.");
    });
    $("share").hidden = $("input").hidden = true;
    $("stop").hidden = false;
    status(`Listening to ${name ?? track.label}`);
    return track;
  } catch (e) {
    status(e.name === "NotAllowedError" ? "Not listening: permission was not given." : `Cannot listen: ${e.message}`);
  }
}

// what browsers do to make speech clearer spoils music
const raw = { echoCancellation: false, noiseSuppression: false, autoGainControl: false };

function share() {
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
  }), "shared sound");
}

async function useInput(id) {
  const device = id ? { deviceId: { exact: id } } : {};
  const track = await listen((devices) => devices.getUserMedia({ audio: { ...raw, channelCount: 2, ...device } }));
  if (!track) return;
  // browsers give the names only after permission
  const inputs = (await navigator.mediaDevices.enumerateDevices()).filter((d) => d.kind === "audioinput");
  $("inputs").replaceChildren(...inputs.map((d) => new Option(d.label, d.deviceId)));
  $("inputs").value = track.getSettings().deviceId;
  $("choose").hidden = !live || inputs.length < 2;
}

async function addImage(file) {
  const image = await createImageBitmap(file);
  const scale = Math.min(1, 2048 / Math.max(image.width, image.height));
  const [w, h] = [image.width, image.height].map((n) => Math.max(1, Math.round(n * scale)));
  const context = new OffscreenCanvas(w, h).getContext("2d");
  context.drawImage(image, 0, 0, w, h);
  player.set_image(file.name.replace(/\.[^.]*$/, ""), w, h, context.getImageData(0, 0, w, h).data);
  status(player.warnings().join("\n"));
}

async function open(files) {
  let last;
  for (const file of files) {
    if (file.name.toLowerCase().endsWith(".milk")) {
      last = file.name.slice(0, -5);
      addPreset(last, await file.text());
    } else if (file.type.startsWith("image/")) {
      await addImage(file).catch((e) => status(`Cannot use ${file.name}: ${e.message}`));
    } else {
      await play(file).catch((e) => status(`Cannot play ${file.name}: ${e.message}`));
    }
  }
  if (last) show(last);
}

function resize() {
  const scale = Math.min(devicePixelRatio || 1, 2);
  const canvas = $("canvas");
  canvas.width = Math.max(1, Math.round(canvas.clientWidth * scale));
  canvas.height = Math.max(1, Math.round(canvas.clientHeight * scale));
  player?.resize(canvas.width, canvas.height);
}

let previous = 0;
let frames = 0;
function tick(now) {
  const playing = live || (audio && !audio.element.paused);
  if (playing) {
    audio.analysers[0].getFloatTimeDomainData(left);
    audio.analysers[1].getFloatTimeDomainData(right);
    if (left.some((v) => v)) document.body.dataset.heard = frames; // for check-web.mjs
  }
  try {
    if (player.frame(playing ? left : silent, playing ? right : silent, (now - previous) / 1000)) {
      status(player.warnings().join("\n"));
      document.body.dataset.playing = $("presets").value;
      nextChange = changeAfter();
    }
    // a long gap means the page was hidden
    if ($("auto").checked && (nextChange -= Math.min((now - previous) / 1000, 0.1)) <= 0) showAnother();
  } catch (e) {
    document.body.dataset.error = e.message;
    status(`Stopped: ${e.message}. Reload the page to restart.`);
    return;
  }
  previous = now;
  document.body.dataset.frames = ++frames;
  requestAnimationFrame(tick);
}

const hdr = matchMedia("(dynamic-range: high)");
const setGlow = () => player?.set_glow($("glow").checked, hdr.matches);

// Why WebGPU cannot draw here, or undefined if it can.
async function findProblem() {
  if (!isSecureContext) {
    return "MilkDroxide draws with WebGPU, which browsers allow only on secure pages. Open this page with an address that starts with https://.";
  }
  if (!navigator.gpu) {
    return "MilkDroxide draws with WebGPU, which is missing or turned off in this browser. Update the browser, or try the latest version of Chrome, Edge, Firefox or Safari.";
  }
  if (!await navigator.gpu.requestAdapter().catch(() => null)) {
    return "MilkDroxide draws with WebGPU, but this browser found no graphics hardware that it can use. Turn on graphics acceleration in the browser's settings, update your graphics driver, then restart the browser.";
  }
}

const supported = findProblem().then((problem) => {
  if (!problem) return true;
  $("reason").textContent = problem;
  $("start").hidden = $("bar").hidden = true;
  $("unsupported").hidden = false;
  return false;
});

async function start() {
  $("start").hidden = true;
  if (!await supported) return;
  try {
    const [names] = await Promise.all([fetch("presets/index.json").then((r) => r.json()), init()]);
    for (const name of names) {
      addPreset(name, await fetch(`presets/${encodeURIComponent(name)}.milk`).then((r) => r.text()));
    }
    resize();
    player = await Player.create($("canvas"));
    if (query.has("enhanced")) $("enhanced").checked = true;
    player.set_enhanced($("enhanced").checked);
    if (query.has("glow")) $("glow").checked = true;
    setGlow();
    show(presets.has(query.get("preset")) ? query.get("preset") : names[Math.floor(Math.random() * names.length)]);
    previous = performance.now();
    requestAnimationFrame(tick);
  } catch (e) {
    document.body.dataset.error = e.message;
    status(`Cannot start: ${e.message}`);
  }
}

let idle;
addEventListener("pointermove", () => {
  document.body.classList.remove("idle");
  clearTimeout(idle);
  idle = setTimeout(() => document.body.classList.add("idle"), 2500);
});
addEventListener("resize", resize);
addEventListener("dragover", (e) => e.preventDefault());
addEventListener("drop", (e) => {
  e.preventDefault();
  if (player) open(e.dataTransfer.files);
});
$("files").addEventListener("change", (e) => player && open(e.target.files));
$("share").addEventListener("click", () => player && share());
$("input").addEventListener("click", () => player && useInput());
$("inputs").addEventListener("change", (e) => useInput(e.target.value));
$("stop").addEventListener("click", () => {
  stopListening();
  status("");
});
$("presets").addEventListener("change", (e) => show(e.target.value));
$("enhanced").addEventListener("change", (e) => player?.set_enhanced(e.target.checked));
$("glow").addEventListener("change", setGlow);
hdr.addEventListener("change", setGlow); // the window can move to another screen
$("go").addEventListener("click", start);
offerListening();
