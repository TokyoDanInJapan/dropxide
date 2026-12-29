// The list of presets: pictures, search, favourites, and which one comes next.
import { $, icon, save, settings, status } from "./page.js";

const presets = new Map(); // name to { source: text or File, label, pack, words, image, row }
const trail = []; // the names shown so far, for going back
let at = -1;
let load = () => {};
let failed = () => {};
let asked = 0;

const built = "MilkDroxide"; // the pack that comes with the page
const own = "Your files";
export const current = () => trail[at];

export function addBuiltIn(name, text) {
  addPreset(name, text, { pack: built, label: name.replace(/^MilkDroxide - /, ""), image: `thumbnails/${encodeURIComponent(name)}.webp` });
}

// MilkDrop's defaults: 16 to 26 seconds each, changing faster when a person asks
const every = Number(new URLSearchParams(location.search).get("every"));
export const changeAfter = () => every || Number(settings.every) || 16 + Math.random() * 10;
const blend = { user: 1.7, auto: 2.7 };

// `loader` gets the text of each preset and how long to blend. `trouble` runs if there is none.
export function onLoad(loader, trouble) {
  load = loader;
  failed = trouble;
}

const isFavourite = (name) => settings.favourites.includes(name);

const isInPack = (preset) => !settings.pack || preset.pack === settings.pack;

// A pack can hold thousands of presets, so the list makes rows only as they come into view.
let matches = [];
const some = 60;

function showMore(count = some) {
  const from = $("presets").children.length;
  $("presets").append(...matches.slice(from, from + count).map((name) => row(name)));
  $("more").hidden = $("presets").children.length >= matches.length;
}
new IntersectionObserver(([seen]) => seen.isIntersecting && showMore(), { rootMargin: "600px" }).observe($("more"));

function filter() {
  const words = $("search").value.toLowerCase().split(/\s+/).filter(Boolean);
  matches = [...presets].filter(([name, preset]) => isInPack(preset)
    && (!settings.onlyFavourites || isFavourite(name))
    && words.every((word) => preset.words.includes(word))).map(([name]) => name);
  // most of the others have no picture yet, and long names
  $("presets").classList.toggle("by-name", matches.some((name) => presets.get(name).pack !== built));
  $("presets").replaceChildren();
  showMore();
  $("no-presets").hidden = matches.length > 0;
  $("no-presets").textContent = settings.onlyFavourites && !settings.favourites.length
    ? "You have no favourites yet. Press the star on a preset to add it."
    : "No presets match.";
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

function row(name) {
  const preset = presets.get(name);
  if (preset.row) return preset.row;
  const { label } = preset;
  preset.row = document.createElement("li");
  const choose = document.createElement("button");
  choose.className = "card";
  choose.dataset.preset = name;
  if (name === current()) choose.setAttribute("aria-current", "true");
  choose.append(Object.assign(document.createElement("span"), { textContent: label, title: label }));
  choose.addEventListener("click", () => show(name));
  const star = document.createElement("button");
  star.className = "icon star";
  star.title = "Favourite";
  star.setAttribute("aria-label", `Favourite ${label}`);
  star.setAttribute("aria-pressed", isFavourite(name));
  star.append(icon("star"));
  star.addEventListener("click", () => {
    const now = !isFavourite(name);
    save({ favourites: now ? [...settings.favourites, name] : settings.favourites.filter((n) => n !== name) });
    star.setAttribute("aria-pressed", now);
    if (settings.onlyFavourites) filter();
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
  else presets.set(name, { source, label, pack, words: words.toLowerCase(), image });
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
  $("pack").replaceChildren(new Option("All presets", ""), ...names.map((name) => new Option(name, name)));
  $("pack").value = names.includes(settings.pack) ? settings.pack : "";
  $("pack").hidden = names.length < 2;
  filter();
}

export function choosePack(name) {
  save({ pack: name });
  updateList();
}

// Adds a pack from GitHub. Gives the name of one of its presets.
export function addPack(name, files) {
  for (const file of files) {
    addPreset(file.url, file, { pack: name, label: file.name.replace(/\.milk$/i, ""), words: file.path });
  }
  updateList();
  return files[Math.floor(Math.random() * files.length)].url;
}

export function removePack(pack) {
  for (const [name, preset] of presets) {
    if (preset.pack === pack) presets.delete(name);
  }
  // going back must not lead to a preset that has gone
  const now = current();
  trail.splice(0, Infinity, ...trail.slice(0, at + 1).filter((name) => presets.has(name) || name === now));
  at = trail.length - 1;
  $("previous-preset").disabled = at < 1;
  if (settings.pack === pack) save({ pack: "" });
  updateList();
}

export const isBuiltIn = () => (presets.get(current())?.pack ?? built) === built;
export const isFromPack = () => {
  const pack = presets.get(current())?.pack;
  return Boolean(pack && pack !== built && pack !== own);
};
export const has = (name) => presets.has(name);

export async function show(name, seconds = blend.user, back = false) {
  if (!back) {
    trail.splice(at + 1, Infinity, name);
    if (trail.length > 200) trail.shift();
    at = trail.length - 1;
  }
  for (const card of $("presets").querySelectorAll("[aria-current]")) card.removeAttribute("aria-current");
  const preset = presets.get(name);
  preset.row?.firstChild.setAttribute("aria-current", "true");
  $("preset-name").textContent = $("preset-name").title = preset.label;
  $("previous-preset").disabled = at < 1;
  const mine = ++asked;
  try {
    const { source } = preset;
    const text = typeof source === "string" ? source : await source.text();
    if (mine === asked) load(text, seconds);
  } catch (e) {
    if (mine !== asked) return;
    status(`Cannot open ${preset.label}: ${e.message}.`);
    failed();
  }
}

export function showNext(seconds = blend.user) {
  if (at < trail.length - 1) return show(trail[++at], seconds, true);
  const inPack = [...presets.keys()].filter((name) => isInPack(presets.get(name)));
  const all = inPack.length ? inPack : [...presets.keys()];
  const favourites = settings.onlyFavourites ? all.filter(isFavourite) : [];
  const others = (favourites.length ? favourites : all).filter((name) => name !== current());
  if (others.length) return show(others[Math.floor(Math.random() * others.length)], seconds);
}

export const showAnother = () => showNext(blend.auto);

export function showPrevious() {
  if (at > 0) show(trail[--at], blend.user, true);
}

// Takes a picture of the preset for the list, if it has none. Call it just after drawing.
export function photograph(canvas) {
  const preset = presets.get(current());
  if (!preset || preset.image) return;
  const small = Object.assign(document.createElement("canvas"), { width: 320, height: 180 });
  const scale = Math.max(320 / canvas.width, 180 / canvas.height);
  const [w, h] = [canvas.width * scale, canvas.height * scale];
  small.getContext("2d").drawImage(canvas, (320 - w) / 2, (180 - h) / 2, w, h);
  preset.image = small.toDataURL("image/jpeg", 0.8);
  if (preset.row) addPicture(preset);
}

$("pack").addEventListener("change", (e) => choosePack(e.target.value));
$("search").addEventListener("input", filter);
$("only-favourites").checked = settings.onlyFavourites;
$("only-favourites").addEventListener("change", (e) => {
  save({ onlyFavourites: e.target.checked });
  filter();
});
$("previous-preset").addEventListener("click", showPrevious);
$("next-preset").addEventListener("click", () => showNext());
