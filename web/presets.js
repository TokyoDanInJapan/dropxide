// The list of presets: pictures, search, favourites, and which one comes next.
import { onLanguage, t } from "./language.js";
import { $, icon, save, settings, status } from "./page.js";

const presets = new Map(); // name to { source: text or File, label, pack, words, image, row }
const trail = []; // the names shown so far, for going back
let at = -1;
let load = () => {};
let failed = () => {};
let asked = 0;

const built = "MilkDroxide"; // the pack that comes with the page
const own = "Your files"; // translated only where it is shown
export const reserved = [built, own]; // names that no other pack can have
export const current = () => trail[at];

export function addBuiltIn(name, text) {
  addPreset(name, text, { pack: built, label: name.replace(/^MilkDroxide - /, ""), image: `thumbnails/${encodeURIComponent(name)}.webp` });
}

// MilkDrop's defaults: 16 to 26 seconds each, changing faster when a person asks
const every = Number(new URLSearchParams(location.search).get("every"));
export const changeAfter = () => every || Number(settings.every) || 16 + Math.random() * 10;
const blend = { user: 1.7, auto: 2.7 };

// `loader` gets the name and text of each preset, and how long to blend. `trouble` runs if there is none.
export function onLoad(loader, trouble) {
  load = loader;
  failed = trouble;
}

const favourites = new Set(settings.favourites);

let chosen = ""; // the pack to show, or "" for all. The one in the settings may not be loaded yet
const isInPack = (preset) => !chosen || preset.pack === chosen;

// A pack can hold thousands of presets, so the list makes rows only as they come into view.
let matches = [];
const some = 60;
const scroller = $("more").parentElement;

function showMore(count = some) {
  const from = $("presets").children.length;
  $("presets").append(...matches.slice(from, from + count).map((name) => row(name)));
  $("more").hidden = $("presets").children.length >= matches.length;
}
new IntersectionObserver(([seen]) => seen.isIntersecting && showMore(), { root: scroller, rootMargin: "600px" }).observe($("more"));

// Japanese keyboards can type wide letters, which this makes ordinary.
const plain = (text) => text.normalize("NFKC").toLowerCase();

// `keep` leaves the reader where they were in the list.
function filter(keep = false) {
  const made = keep ? $("presets").children.length : 0;
  const top = keep ? scroller.scrollTop : 0;
  const words = plain($("search").value).split(/\s+/).filter(Boolean);
  matches = [...presets].filter(([name, preset]) => isInPack(preset)
    && (!settings.onlyFavourites || favourites.has(name))
    && words.every((word) => preset.words.includes(word))).map(([name]) => name);
  // most of the others have no picture yet, and long names
  $("presets").classList.toggle("by-name", matches.some((name) => presets.get(name).pack !== built));
  $("presets").replaceChildren();
  showMore(Math.max(some, made));
  scroller.scrollTop = top;
  $("no-presets").hidden = matches.length > 0;
  $("no-presets").textContent = settings.onlyFavourites && !favourites.size
    ? t("You have no favourites yet. Press the star on a preset to add it.")
    : t("No presets match.");
}

function addPicture(preset) {
  const picture = new Image(320, 180);
  picture.loading = "lazy";
  picture.alt = "";
  picture.src = preset.image;
  // a preset without a picture keeps its plain background
  picture.addEventListener("error", () => picture.remove());
  preset.row.firstChild.prepend(picture);
}

let marked; // the card of the current preset
function mark(card) {
  marked?.removeAttribute("aria-current");
  marked = card;
  marked?.setAttribute("aria-current", "true");
}

function row(name) {
  const preset = presets.get(name);
  if (preset.row) return preset.row;
  const { label } = preset;
  preset.row = document.createElement("li");
  const choose = document.createElement("button");
  choose.className = "card";
  choose.dataset.preset = name;
  if (name === current()) mark(choose);
  choose.append(Object.assign(document.createElement("span"), { textContent: label, title: label }));
  choose.addEventListener("click", () => show(name));
  const star = document.createElement("button");
  star.className = "icon star";
  star.title = t("Favourite");
  star.setAttribute("aria-label", t("Favourite {0}", label));
  star.setAttribute("aria-pressed", favourites.has(name));
  star.append(icon("star"));
  star.addEventListener("click", () => {
    const now = !favourites.delete(name);
    if (now) favourites.add(name);
    save({ favourites: [...favourites] });
    star.setAttribute("aria-pressed", now);
    if (!settings.onlyFavourites) return;
    // this row goes, so its neighbour takes the focus
    const rows = $("presets").children;
    const place = [...rows].indexOf(preset.row);
    filter(true);
    (rows[Math.min(place, rows.length - 1)]?.lastChild ?? $("only-favourites")).focus();
  });
  preset.row.append(choose, star);
  if (preset.image) addPicture(preset);
  return preset.row;
}

// `image` is the address of a picture. Without one, the page takes a picture as the preset plays.
// `words` are what the search looks through. Call updateList() after adding presets.
export function addPreset(name, source, { image, pack = own, label = name, words = label } = {}) {
  const old = presets.get(name);
  if (old) old.source = source;
  else presets.set(name, { source, label, pack, words: plain(words), image });
}

// Brings the preset that is playing into view.
export function scrollToCurrent() {
  const place = matches.indexOf(current());
  const made = $("presets").children.length;
  if (place < 0 || place > 1000) return;
  if (place >= made) showMore(place - made + some);
  presets.get(current()).row.scrollIntoView({ block: "nearest" });
}

// Lists the packs there are to choose from, and shows the presets of the chosen one.
export function updateList() {
  const names = [...new Set([...presets.values()].map((preset) => preset.pack))];
  $("pack").replaceChildren(new Option(t("All presets"), ""), ...names.map((name) => new Option(name === own ? t("Your files") : name, name)));
  const before = chosen;
  chosen = $("pack").value = names.includes(settings.pack) ? settings.pack : "";
  $("pack").hidden = names.length < 2;
  filter(chosen === before);
}

export function choosePack(name) {
  save({ pack: name });
  updateList();
}

export const hasPack = (name) => [...presets.values()].some((preset) => preset.pack === name);

// Adds a pack from GitHub. Gives the name of one of its presets. Call updateList() afterwards.
export function addPack(name, files) {
  for (const file of files) {
    addPreset(file.url, file, { pack: name, label: file.name.replace(/\.milk$/i, ""), words: file.path });
  }
  return files[Math.floor(Math.random() * files.length)].url;
}

export function removePack(pack) {
  for (const [name, preset] of presets) {
    if (preset.pack === pack) presets.delete(name);
  }
  // going back must not lead to a preset that has gone. The current one plays on until the next
  trail.splice(0, Infinity, ...trail.slice(0, at + 1).filter((name, i) => presets.has(name) || i === at));
  at = trail.length - 1;
  $("previous-preset").disabled = at < 1;
  if (settings.pack === pack) save({ pack: "" });
  updateList();
}

export const isBuiltIn = (name) => (presets.get(name)?.pack ?? built) === built;
export const isFromPack = (name) => presets.has(name) && !reserved.includes(presets.get(name).pack);
export const has = (name) => presets.has(name);

export async function show(name, seconds = blend.user, back = false) {
  if (!back) {
    trail.splice(presets.has(current()) ? at + 1 : at, Infinity, name);
    if (trail.length > 200) trail.shift();
    at = trail.length - 1;
  }
  const preset = presets.get(name);
  mark(preset.row?.firstChild);
  $("preset-name").textContent = $("preset-name").title = preset.label;
  $("previous-preset").disabled = at < 1;
  const mine = ++asked;
  try {
    const { source } = preset;
    const text = typeof source === "string" ? source : await source.text();
    if (mine === asked) load(name, text, seconds);
  } catch (e) {
    if (mine !== asked) return;
    status(t("Cannot open {0}: {1}.", preset.label, e.message));
    failed();
  }
}

export function showNext(seconds = blend.user) {
  if (at < trail.length - 1) return show(trail[++at], seconds, true);
  const all = [...presets].filter(([, preset]) => isInPack(preset)).map(([name]) => name);
  const liked = settings.onlyFavourites ? all.filter((name) => favourites.has(name)) : [];
  const others = (liked.length ? liked : all).filter((name) => name !== current());
  if (others.length) return show(others[Math.floor(Math.random() * others.length)], seconds);
}

export const showAnother = () => showNext(blend.auto);

export function showPrevious() {
  if (at < 1) return;
  if (!presets.has(current())) trail.length = at;
  show(trail[--at], blend.user, true);
}

// Takes a picture of the preset for the list, if it has none. Call it just after drawing.
export function photograph(name, canvas) {
  const preset = presets.get(name);
  if (!preset || preset.image) return;
  const small = Object.assign(document.createElement("canvas"), { width: 320, height: 180 });
  const scale = Math.max(320 / canvas.width, 180 / canvas.height);
  const [w, h] = [canvas.width * scale, canvas.height * scale];
  small.getContext("2d").drawImage(canvas, (320 - w) / 2, (180 - h) / 2, w, h);
  preset.image = small.toDataURL("image/jpeg", 0.8);
  if (preset.row) addPicture(preset);
}

$("pack").addEventListener("change", (e) => choosePack(e.target.value));
$("search").addEventListener("input", () => filter());
$("only-favourites").checked = settings.onlyFavourites;
$("only-favourites").addEventListener("change", (e) => {
  save({ onlyFavourites: e.target.checked });
  filter();
});
$("previous-preset").addEventListener("click", showPrevious);
$("next-preset").addEventListener("click", () => showNext());
onLanguage(() => {
  for (const preset of presets.values()) preset.row = undefined; // the list makes them again
  updateList();
});
