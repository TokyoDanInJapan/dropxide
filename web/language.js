// The language of the page: English, or Japanese from the list in ja.js.
import ja from "./ja.js";
import { $, save, settings } from "./page.js";

// The first of the person's languages that the page has.
const preferred = () => navigator.languages.map((name) => name.slice(0, 2).toLowerCase()).find((name) => name === "ja" || name === "en");
const known = (name) => (name === "ja" || name === "en" ? name : undefined);
// the address wins over what this browser remembers
let language = known(new URLSearchParams(location.search).get("lang")) ?? known(settings.language) ?? preferred() ?? "en";

// Gives some English text in the page's language. {0}, {1} and so on stand for `values`.
// Text without a translation stays in English.
export function t(text, ...values) {
  const words = (language === "ja" && Object.hasOwn(ja, text)) ? ja[text] : text;
  return words.replace(/\{(\d)\}/g, (_, i) => values[i]);
}

const listeners = [];
// `listener` writes again any text that a script put on the page.
export const onLanguage = (listener) => listeners.push(listener);

// Each of these writes one piece of the text in index.html.
const fixed = [];
const tidy = (text) => text.trim().replace(/\s+/g, " ");
const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
while (walker.nextNode()) {
  const node = walker.currentNode;
  const english = node.data;
  // Japanese has no spaces between words
  if (tidy(english)) fixed.push(() => { node.data = language === "ja" && Object.hasOwn(ja, tidy(english)) ? t(tidy(english)) : english; });
}
for (const name of ["title", "aria-label", "placeholder"]) {
  for (const element of document.querySelectorAll(`[${name}]`)) {
    const english = element.getAttribute(name);
    fixed.push(() => element.setAttribute(name, t(english)));
  }
}

function show() {
  document.documentElement.lang = language === "ja" ? "ja" : "en-GB";
  for (const write of fixed) write();
  $("language").value = language;
  for (const button of document.querySelectorAll(".language")) {
    // each language is named in its own words
    button.textContent = language === "ja" ? "English" : "日本語";
    button.lang = language === "ja" ? "en" : "ja";
  }
}

function choose(name) {
  language = name;
  save({ language });
  show();
  for (const listener of listeners) listener();
}

show();
$("language").addEventListener("change", (e) => choose(e.target.value));
for (const button of document.querySelectorAll(".language")) {
  button.addEventListener("click", () => choose(language === "ja" ? "en" : "ja"));
}
