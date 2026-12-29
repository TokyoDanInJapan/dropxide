// What every part of the page shares: finding elements, messages, and settings kept in this browser.
export const $ = (id) => document.getElementById(id);

let clearing;
// Shows a message for a while, or until the next one if `keep` is set.
export function status(text, keep = false) {
  clearTimeout(clearing);
  $("status").textContent = text;
  if (text && !keep) clearing = setTimeout(() => status(""), 8000);
}

const key = "milkdroxide";
export const settings = { auto: true, every: "", enhanced: true, glow: false, volume: 1, shuffle: false, favourites: [], onlyFavourites: false, packs: [], pack: "", limit: "", limitAdded: true, language: "" };
try {
  Object.assign(settings, JSON.parse(localStorage.getItem(key)));
} catch {
  // storage can be turned off. The page then starts with its defaults
}

export function save(changes) {
  Object.assign(settings, changes);
  try {
    localStorage.setItem(key, JSON.stringify(settings));
  } catch {
    // the settings last until the page closes
  }
}

export function icon(name) {
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("aria-hidden", "true");
  svg.appendChild(document.createElementNS(svg.namespaceURI, "use")).setAttribute("href", `#i-${name}`);
  return svg;
}

export const withoutExtension = (name) => name.replace(/\.[^.]*$/, "");
