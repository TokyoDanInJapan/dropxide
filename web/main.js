import init, { Player } from "./pkg/dropxide_web.js";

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

async function play(file) {
  if (!audio) {
    const context = new AudioContext();
    const element = new Audio();
    element.loop = true;
    const source = context.createMediaElementSource(element);
    const splitter = context.createChannelSplitter(2);
    // a mono file would otherwise leave the right channel silent
    const stereo = new GainNode(context, { channelCount: 2, channelCountMode: "explicit" });
    source.connect(context.destination);
    source.connect(stereo).connect(splitter);
    const analysers = [0, 1].map((channel) => {
      const node = new AnalyserNode(context, { fftSize: 1024 });
      splitter.connect(node, channel);
      return node;
    });
    audio = { context, element, analysers };
  }
  URL.revokeObjectURL(audio.element.src);
  audio.element.src = URL.createObjectURL(file);
  await audio.context.resume();
  await audio.element.play();
  status(`Playing ${file.name}`);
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
  const playing = audio && !audio.element.paused;
  if (playing) {
    audio.analysers[0].getFloatTimeDomainData(left);
    audio.analysers[1].getFloatTimeDomainData(right);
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

async function start() {
  $("start").hidden = true;
  try {
    if (!navigator.gpu) throw new Error("this browser has no WebGPU");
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
    show(presets.has(query.get("preset")) ? query.get("preset") : names[0]);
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
$("presets").addEventListener("change", (e) => show(e.target.value));
$("enhanced").addEventListener("change", (e) => player?.set_enhanced(e.target.checked));
$("glow").addEventListener("change", setGlow);
hdr.addEventListener("change", setGlow); // the window can move to another screen
$("go").addEventListener("click", start);
