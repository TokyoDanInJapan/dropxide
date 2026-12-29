import init, { Player } from "./pkg/milkdroxide_web.js";
import { onLanguage, t } from "./language.js";
import { $, save, settings, status, withoutExtension } from "./page.js";
import { addMusic, samples, share, toggle, useInput } from "./music.js";
import * as github from "./github.js";
import * as presets from "./presets.js";

const query = new URLSearchParams(location.search);
let player;
let loading; // the name of the preset that the player is preparing
let playing; // the name of the one on the screen
let nextChange = Infinity; // seconds of playing left before the next preset
let photo = Infinity; // seconds of playing left before the preset's picture is taken

presets.onLoad((name, text, seconds) => {
  const seed = query.has("seed") ? Number(query.get("seed")) : Math.random() * 2 ** 32;
  player.load(text, seed, seconds);
  loading = name;
  nextChange = photo = Infinity; // until it starts
}, () => { nextChange = presets.changeAfter(); });

// The player gives its warnings in English, with any details after a colon.
function translate(warning) {
  const at = warning.indexOf(": ") + 2;
  return at < 2 ? t(warning) : t(`${warning.slice(0, at)}{0}`, warning.slice(at));
}

let warned = false;
function showWarnings() {
  const warnings = player.warnings().join("\n");
  document.body.dataset.warnings = warnings; // for check-web.mjs
  if (warnings || warned) status(player.warnings().map(translate).join("\n"));
  warned = Boolean(warnings);
}

// Fetches the images that a preset from a pack needs, then says what is still missing.
const sought = new Set();
async function findImages() {
  const names = presets.isFromPack(playing) ? player.missing_images().filter((name) => !sought.has(name)) : [];
  for (const name of names) {
    sought.add(name);
    try {
      const blob = await github.findImage(name);
      if (blob) await addImage(blob, name);
    } catch {
      // the message below names it
      sought.delete(name);
    }
  }
  showWarnings();
}

async function addImage(file, name = withoutExtension(file.name)) {
  const image = await createImageBitmap(file);
  const scale = Math.min(1, 2048 / Math.max(image.width, image.height));
  const [w, h] = [image.width, image.height].map((n) => Math.max(1, Math.round(n * scale)));
  const context = new OffscreenCanvas(w, h).getContext("2d");
  context.drawImage(image, 0, 0, w, h);
  image.close();
  player.set_image(name, w, h, context.getImageData(0, 0, w, h).data);
}

const isMusic = (file) => /^(audio|video)\//.test(file.type) || /\.(mp3|flac|ogg|oga|opus|m4a|aac|wav|weba|aif|aiff)$/i.test(file.name);

// `folder` says that the files came from a folder, where pictures are usually album covers.
async function open(files, folder = false) {
  const started = begin();
  const music = files.filter(isMusic);
  addMusic(folder ? music.sort((a, b) => (a.webkitRelativePath || a.name).localeCompare(b.webkitRelativePath || b.name, undefined, { numeric: true })) : music);
  const milk = files.filter((file) => /\.milk$/i.test(file.name));
  const images = folder ? [] : files.filter((file) => file.type.startsWith("image/"));
  if (!music.length && !milk.length && !images.length) {
    status(folder ? t("That folder has no music or presets.") : t("MilkDroxide opens music, .milk presets and images."));
  }
  if (!milk.length && !images.length || !await started) return;
  for (const file of images) {
    await addImage(file).then(showWarnings).catch((e) => status(t("Cannot use {0}: {1}", file.name, e.message)));
  }
  for (const file of milk) presets.addPreset(withoutExtension(file.name), file);
  presets.updateList();
  if (!milk.length) return;
  if (settings.pack) presets.choosePack("");
  presets.show(withoutExtension(milk.at(-1).name));
}

// Makes the list of packs agree with the ones that are loaded.
function showPacks() {
  const loaded = settings.packs.filter((pack) => !github.packs.some((p) => p.url === pack.url));
  $("packs").replaceChildren(...[...github.packs, ...loaded].map((pack) => {
    const has = settings.packs.some((p) => p.url === pack.url);
    const row = document.createElement("li");
    const words = document.createElement("span");
    words.append(Object.assign(document.createElement("strong"), { textContent: pack.name }), pack.about ? t(pack.about) : pack.url);
    const button = document.createElement("button");
    button.textContent = has ? t("Remove") : t("Load");
    button.setAttribute("aria-label", has ? t("Remove {0}", pack.name) : t("Load {0}", pack.name));
    button.dataset.pack = pack.url;
    button.addEventListener("click", async () => {
      if (has) {
        const { name } = settings.packs.find((p) => p.url === pack.url);
        save({ packs: settings.packs.filter((p) => p.url !== pack.url) });
        presets.removePack(name);
        showPacks();
      } else {
        button.disabled = true;
        await openAddress(pack.url);
        button.disabled = false;
      }
      // the button may have been replaced, or have lost the focus while it was off
      if (document.activeElement !== document.body) return;
      const same = [...$("packs").querySelectorAll("button")].find((b) => b.dataset.pack === pack.url);
      (same ?? $("address")).focus();
    });
    row.append(words, button);
    return row;
  }));
}

// Loads a pack, folder or preset from its address on GitHub.
async function openAddress(address) {
  const url = address.trim();
  if (!github.isGitHub(url)) return status(t("MilkDroxide can load presets only from addresses on github.com."));
  if (!await begin()) return;
  status(t("Asking GitHub…"), true);
  try {
    const { name, files } = await github.open(url);
    if (!files.length) throw new Error(t("there are no .milk presets there"));
    if (!name) {
      // one preset on its own
      const [file] = files;
      presets.addPreset(file.url, file, { label: withoutExtension(file.name) });
      presets.choosePack(""); // also updates the list
      status("");
      presets.show(file.url);
    } else {
      const saved = settings.packs.find((pack) => pack.url === url);
      // packs are told apart by name
      const taken = [...presets.reserved, ...settings.packs.map((pack) => pack.name)].includes(name);
      const own = saved?.name ?? (taken ? url : name);
      // a saved pack is not loaded if GitHub could not be reached
      if (!presets.hasPack(own)) {
        const first = presets.addPack(own, files);
        sought.clear(); // it can bring images that were missing
        if (!saved) save({ packs: [...settings.packs, { name: own, url }] });
        presets.choosePack(own);
        presets.show(first);
      }
      status((files.length === 1 ? t("Loaded 1 preset from {0}.", name) : t("Loaded {0} presets from {1}.", files.length.toLocaleString("en-GB"), name))
        + (settings.limitAdded ? t(" They play at up to 60 frames per second.") : ""));
      showPacks();
    }
    return true;
  } catch (e) {
    status(t("Cannot load presets: {0}.", e.message));
  }
}

// Lists again the packs that were loaded on an earlier visit.
async function reloadPacks() {
  for (const { name, url } of settings.packs) {
    try {
      const { files } = await github.open(url);
      if (!files.length || !settings.packs.some((pack) => pack.url === url)) continue;
      presets.addPack(name, files);
      presets.updateList();
      sought.clear();
    } catch (e) {
      status(t("Cannot load {0}: {1}.", name, e.message));
    }
  }
}

// Every file inside the dropped folders.
async function filesIn(entries) {
  const found = [];
  for (const entry of entries) {
    if (entry.isFile) {
      found.push(await new Promise((done, fail) => entry.file(done, fail)));
    } else {
      const reader = entry.createReader();
      // each call gives only some of the folder
      for (let some; (some = await new Promise((done, fail) => reader.readEntries(done, fail))).length;) {
        found.push(...await filesIn(some));
      }
    }
  }
  return found;
}

function drop(data) {
  if (!canRun) return;
  if (!data.files.length) {
    const address = (data.getData("text/uri-list") || data.getData("text/plain")).split("\n").find((line) => line.trim() && !line.startsWith("#"));
    if (address) openAddress(address);
    return;
  }
  // the browser forgets these after this event
  const entries = [...data.items].map((item) => item.webkitGetAsEntry?.()).filter(Boolean);
  if (!entries.some((entry) => entry.isDirectory)) return open([...data.files]);
  return filesIn(entries).then((files) => open(files, true)).catch((e) => status(t("Cannot read the folder: {0}", e.message)));
}

function resize() {
  const scale = Math.min(devicePixelRatio || 1, 2);
  const canvas = $("canvas");
  canvas.width = Math.max(1, Math.round(canvas.clientWidth * scale));
  canvas.height = Math.max(1, Math.round(canvas.clientHeight * scale));
  player?.resize(canvas.width, canvas.height);
}

// Many older presets move by a fixed amount in each frame, so they run too fast on fast screens.
let limit = Infinity; // frames per second
let builtIn = true; // whether the preset on the screen came with the page
function setLimit() {
  limit = Math.min(Number(settings.limit) || Infinity, !builtIn && settings.limitAdded ? 60 : Infinity);
  document.body.dataset.limit = limit; // for check-web.mjs
  player?.set_limit(limit);
}

let previous = 0;
let frames = 0;
let due = 0; // when the next frame may be drawn, if there is a limit
function tick(now) {
  // screens are not exactly on time, so allow 2 milliseconds
  if (now < due - 2) {
    requestAnimationFrame(tick);
    return;
  }
  due = Math.max(due + 1000 / limit, now);
  const [left, right] = samples();
  if (left.some((v) => v)) document.body.dataset.heard = frames; // for check-web.mjs
  try {
    if (player.frame(left, right, (now - previous) / 1000)) {
      playing = loading;
      if (presets.isFromPack(playing) && player.missing_images().length) findImages();
      else showWarnings();
      document.body.dataset.playing = playing;
      builtIn = presets.isBuiltIn(playing);
      setLimit();
      nextChange = presets.changeAfter();
      photo = 5; // after the blend from the last preset
    }
    // a long gap means the page was hidden
    const passed = Math.min((now - previous) / 1000, 0.1);
    if ((photo -= passed) <= 0) {
      photo = Infinity;
      presets.photograph(playing, $("canvas"));
    }
    if (settings.auto && (nextChange -= passed) <= 0) {
      nextChange = presets.changeAfter(); // in case there is no other preset
      presets.showAnother();
    }
  } catch (e) {
    document.body.dataset.error = e.message;
    status(t("Stopped: {0}. Reload the page to restart.", e.message), true);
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
    return t("MilkDroxide draws with WebGPU, which browsers allow only on secure pages. Open this page with an address that starts with https://.");
  }
  if (!navigator.gpu) {
    return t("MilkDroxide draws with WebGPU, which is missing or turned off in this browser. Update the browser, or try the latest version of Chrome, Edge, Firefox or Safari.");
  }
  if (!await navigator.gpu.requestAdapter().catch(() => null)) {
    return t("MilkDroxide draws with WebGPU, but this browser found no graphics hardware that it can use. Turn on graphics acceleration in the browser's settings, update your graphics driver, then restart the browser.");
  }
}

let canRun = true;
const supported = findProblem().then((problem) => {
  if (!problem) return true;
  canRun = false;
  $("reason").textContent = problem;
  $("start").hidden = $("ui").hidden = true;
  $("unsupported").hidden = false;
  return false;
});

async function start() {
  $("start").hidden = true;
  if (!await supported) return false;
  $("ui").hidden = false;
  wake();
  const loadingText = t("Loading…");
  status(loadingText, true);
  try {
    const [names] = await Promise.all([fetch("presets/index.json").then((r) => r.json()), init()]);
    const texts = await Promise.all(names.map((name) => fetch(`presets/${encodeURIComponent(name)}.milk`).then((r) => r.text())));
    names.forEach((name, i) => presets.addBuiltIn(name, texts[i]));
    presets.updateList();
    resize();
    player = await Player.create($("canvas"));
    player.set_enhanced($("enhanced").checked);
    if (query.has("transition")) player.set_transition(query.get("transition"));
    setGlow();
    if ($("status").textContent === loadingText) status("");
    const asked = query.get("preset");
    presets.show(presets.has(asked) ? asked : names[Math.floor(Math.random() * names.length)]);
    previous = performance.now();
    requestAnimationFrame(tick);
    reloadPacks();
    return true;
  } catch (e) {
    document.body.dataset.error = e.message;
    status(t("Cannot start: {0}", e.message), true);
    return false;
  }
}

let starting;
const begin = () => (starting ??= start());

// One panel is open at a time.
const panels = ["music", "presets", "settings"];
function openPanel(name, focus = true) {
  const from = panels.find((p) => !$(`${p}-panel`).hidden);
  for (const p of panels) {
    $(`${p}-panel`).hidden = p !== name;
    $(p === "presets" ? "show-presets" : p).setAttribute("aria-expanded", p === name);
  }
  if (name && focus) $(`${name}-panel`).focus();
  if (name === "presets") presets.scrollToCurrent();
  if (!name && from) $(from === "presets" ? "show-presets" : from).focus({ focusVisible: false });
  wake();
}
const togglePanel = (name) => openPanel($(`${name}-panel`).hidden ? name : undefined);

let idle;
function wake() {
  document.body.classList.remove("idle");
  clearTimeout(idle);
  idle = setTimeout(() => {
    if (panels.every((p) => $(`${p}-panel`).hidden)) document.body.classList.add("idle");
  }, 3000);
}
for (const event of ["pointermove", "pointerdown", "keydown", "focusin"]) addEventListener(event, wake);

function toggleFullScreen() {
  if (document.fullscreenElement) document.exitFullscreen();
  else document.documentElement.requestFullscreen?.().catch(() => {});
}

const keys = {
  " ": toggle,
  n: () => presets.showNext(),
  p: () => presets.showPrevious(),
  a: () => $("auto").click(),
  m: () => togglePanel("music"),
  l: () => togglePanel("presets"),
  s: () => togglePanel("settings"),
  f: toggleFullScreen,
};
addEventListener("keydown", (e) => {
  // while someone types Japanese, keys such as Escape belong to the keyboard
  if (!player || e.isComposing || e.ctrlKey || e.altKey || e.metaKey) return;
  if (e.key === "Escape") return openPanel();
  if (e.target.matches("input:not([type=checkbox], [type=range]), select")) return;
  // the space bar presses the button that has the focus
  if (e.key === " " && e.target.matches("button, input")) return;
  const action = keys[e.key.toLowerCase()];
  if (!action || e.repeat) return;
  e.preventDefault();
  action();
});

addEventListener("resize", resize);
let dragging;
addEventListener("dragover", (e) => {
  e.preventDefault();
  if (!canRun || !e.dataTransfer.types.some((type) => type === "Files" || type === "text/uri-list")) return;
  document.body.classList.add("dragging");
  // the browser repeats this event while the files are over the page
  clearTimeout(dragging);
  dragging = setTimeout(() => document.body.classList.remove("dragging"), 400);
});
// what is dragged from the page itself is not meant for it
addEventListener("dragstart", (e) => e.preventDefault());
addEventListener("drop", (e) => {
  e.preventDefault();
  document.body.classList.remove("dragging");
  drop(e.dataTransfer);
});

for (const [button, input] of [
  ["go-music", "music-files"], ["add-music", "music-files"], ["add-files", "music-files"],
  ["add-folder", "music-folder"], ["add-presets", "preset-files"],
]) $(button).addEventListener("click", () => $(input).click());
if (!("webkitdirectory" in $("music-folder"))) $("add-folder").hidden = true;
for (const id of ["music-files", "music-folder", "preset-files"]) {
  $(id).addEventListener("change", (e) => {
    open([...e.target.files], id === "music-folder");
    e.target.value = ""; // so that the same files can be chosen again
  });
}

function showGet(on) {
  $("get").hidden = !on;
  $("choose-preset").hidden = on;
  $("get-presets").setAttribute("aria-expanded", on);
  $("get-presets").textContent = on ? t("Back to the list") : t("Add presets");
}
$("get-presets").addEventListener("click", () => showGet($("get").hidden));
$("address-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  if (await openAddress($("address").value)) $("address").value = "";
});
showPacks();

$("go").addEventListener("click", begin);
// ask for the sound at once, while the browser still counts the click
$("start-share").addEventListener("click", () => { share(); begin(); });
$("start-input").addEventListener("click", () => { useInput(); begin(); });
$("music").addEventListener("click", () => togglePanel("music"));
$("show-presets").addEventListener("click", () => togglePanel("presets"));
$("settings").addEventListener("click", () => togglePanel("settings"));
for (const close of document.querySelectorAll(".close")) close.addEventListener("click", () => openPanel());
$("full-screen").hidden = !document.fullscreenEnabled;
$("full-screen").addEventListener("click", toggleFullScreen);

$("auto").checked = settings.auto;
$("auto").addEventListener("change", (e) => {
  save({ auto: e.target.checked });
  nextChange = presets.changeAfter();
  status(e.target.checked ? t("Presets change automatically.") : t("Staying on this preset."));
});
$("every").value = settings.every;
$("every").addEventListener("change", (e) => {
  save({ every: e.target.value });
  nextChange = presets.changeAfter();
});
// the address wins over what this browser remembers
$("enhanced").checked = query.has("enhanced") || (settings.enhanced && !query.has("classic"));
$("enhanced").addEventListener("change", (e) => {
  save({ enhanced: e.target.checked });
  player?.set_enhanced(e.target.checked);
});
$("glow").checked = settings.glow || query.has("glow");
$("glow").addEventListener("change", (e) => {
  save({ glow: e.target.checked });
  setGlow();
});
$("limit").value = settings.limit;
$("limit").addEventListener("change", (e) => {
  save({ limit: e.target.value });
  setLimit();
});
// the same choice, where presets are added and in the settings
for (const box of document.querySelectorAll(".limit-added")) {
  box.checked = settings.limitAdded;
  box.addEventListener("change", () => {
    save({ limitAdded: box.checked });
    for (const other of document.querySelectorAll(".limit-added")) other.checked = box.checked;
    setLimit();
  });
}
hdr.addEventListener("change", setGlow); // the window can move to another screen
onLanguage(async () => {
  showPacks();
  showGet(!$("get").hidden);
  if (!canRun) $("reason").textContent = await findProblem();
});
