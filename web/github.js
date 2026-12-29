// Packs of presets on GitHub. The page asks GitHub for the list of files, and for each preset as it plays.
import { t } from "./language.js";
import { withoutExtension } from "./page.js";

const visualizer = "https://github.com/projectM-visualizer/";
const original = "projectM-visualizer/presets-milkdrop-original/master/Milkdrop-Original/";
const sampler = [
  original + "Phat+fiShbRaiN+Eo.S_Mandala_Chasers_remix.milk",
  original + "Flexi - Milkcore [Martin's ripple on water insertion].milk",
  original + "martin - fruit machine.milk",
  original + "ORB - Fireworks Sparkle.milk",
  original + "Eo.S. + Geiss - glowsticks v2 03 music shifter edit b (water mix).milk",
  original + "phat + Eo.S. - PeopleWhoEatAcid_phatColoursV2.milk",
  original + "3dRaGoNs & Unchained - Dragon Science.milk",
  original + "Flexi - smashing fractals [acid etching mix].milk",
  original + "EMPR - Random - They're so cute, Dad can I keep one!.milk",
  original + "Eo.S. + Phat - chasers 19 Portal.milk",
  original + "Phat_Zylot_Eo.S. work with lines.milk",
  original + "Rovastar - Torrid Tales.milk",
  "projectM-visualizer/presets-cream-of-the-crop/master/Fractal/Nested Pyramid/Idiot - 9-7-02 (Remix 2).milk",
];

// the packs that Milkslop recommends: https://github.com/TokyoDanInJapan/milkslop
export const packs = [
  { name: "Sampler", about: "13 presets that differ as much as possible", url: "sampler" },
  { name: "MilkDrop original", about: "552 presets that came with the last MilkDrop", url: `${visualizer}presets-milkdrop-original` },
  { name: "Cream of the Crop", about: "9,795 of the best, picked by Jason Fletcher", url: `${visualizer}presets-cream-of-the-crop` },
  { name: "projectM classic", about: "4,189 older presets", url: `${visualizer}presets-projectm-classic` },
];
const textures = `${visualizer}presets-milkdrop-texture-pack`;

const encode = (path) => path.split("/").map(encodeURIComponent).join("/");
const rawAddress = (path) => `https://raw.githubusercontent.com/${encode(path)}`;

async function get(url) {
  const answer = await fetch(url).catch(() => {
    throw new Error(t("GitHub cannot be reached"));
  });
  if (answer.ok) return answer;
  if (answer.status === 403 || answer.status === 429) throw new Error(t("GitHub limits how often it can be asked. Try again in an hour"));
  if (answer.status === 404) throw new Error(t("GitHub has nothing public at that address"));
  throw new Error(t("GitHub answered with error {0}", answer.status));
}

// A file that is fetched when it is needed. It has what the page uses of a File.
const remote = (path) => ({
  path,
  name: path.split("/").at(-1),
  url: rawAddress(path),
  text: async () => (await get(rawAddress(path))).text(),
  blob: async () => (await get(rawAddress(path))).blob(),
});

// Splits the address of a repository, folder or file. Gives undefined if it is not one on GitHub.
function parse(address) {
  let url;
  try {
    url = new URL(/^[a-z]+:/i.test(address) ? address : `https://${address}`);
  } catch {
    return undefined;
  }
  const parts = url.pathname.split("/").filter(Boolean).map((part) => {
    try {
      return decodeURIComponent(part);
    } catch {
      return part;
    }
  });
  const [owner, repo, ...rest] = parts;
  if (!owner || !repo) return undefined;
  if (url.hostname === "raw.githubusercontent.com") return { owner, repo, file: rest.join("/") };
  if (!/^(www\.)?github\.com$/.test(url.hostname)) return undefined;
  const [kind, ...where] = rest;
  const name = repo.replace(/\.git$/, "");
  if (kind === "blob" || kind === "raw") return { owner, repo: name, file: where.join("/") };
  if (kind === "tree") return { owner, repo: name, ref: where[0], folder: where.slice(1).join("/") };
  return { owner, repo: name, folder: "" };
}

export const isGitHub = (address) => address === "sampler" || Boolean(parse(address));

const isImage = (path) => /\.(jpe?g|png|bmp|gif|webp)$/i.test(path);
const images = new Map(); // lower-case name to file, from every pack so far

// Gives { name, files } for the presets at an address.
export async function open(address) {
  if (address === "sampler") return { name: "Sampler", files: sampler.map(remote) };
  const place = parse(address);
  if (!place) throw new Error(t("that is not the address of anything on GitHub"));
  const { owner, repo, ref = "HEAD", folder, file } = place;
  if (file !== undefined) {
    if (!/\.milk$/i.test(file)) throw new Error(t("that file is not a .milk preset"));
    return { files: [remote(`${owner}/${repo}/${file}`)] };
  }
  const answer = await get(`https://api.github.com/repos/${encode(`${owner}/${repo}`)}/git/trees/${encodeURIComponent(ref)}?recursive=1`);
  const { tree } = await answer.json();
  const paths = tree.filter((item) => item.type === "blob" && (!folder || item.path.startsWith(`${folder}/`))).map((item) => item.path);
  for (const path of paths.filter(isImage)) {
    const image = remote(`${owner}/${repo}/${ref}/${path}`);
    images.set(withoutExtension(image.name).toLowerCase(), image);
  }
  const files = paths.filter((path) => /\.milk$/i.test(path)).map((path) => remote(`${owner}/${repo}/${ref}/${path}`));
  const known = packs.find((pack) => pack.url === address);
  return { name: known?.name ?? [repo, folder].filter(Boolean).join("/"), files };
}

let texturePack;
// Finds an image that a preset asks for, in the packs or in the texture pack they share.
export async function findImage(name) {
  const key = name.toLowerCase();
  if (!images.has(key)) {
    texturePack ??= open(textures).catch((e) => {
      texturePack = undefined;
      throw e;
    });
    await texturePack;
  }
  return images.get(key)?.blob();
}
