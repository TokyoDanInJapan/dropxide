#!/usr/bin/env node
// Convert between .milk files, which number every line of code, and a readable
// form that is easy to edit.
//
//   milk.mjs unpack <out-dir> <file.milk>...   write <name>.txt files
//   milk.mjs pack <out-dir> <file.txt>...      write <name>.milk files
//
// If the folder that `pack` writes to has an index.json, it lists every preset there.
import { existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { basename, join } from "node:path";

const HEADER = /^\[(settings|init|frame|pixel|warp|comp|wave [0-3]|shape [0-3]|wave [0-3] (?:init|frame|point)|shape [0-3] (?:init|frame))\]$/;
const SHADER = { warp: "warp_", comp: "comp_" };
/** Every section, in the order MilkDrop writes them, with its prefix in the file. */
const SECTIONS = [["settings", ""]];
for (const i of [0, 1, 2, 3]) {
  SECTIONS.push([`wave ${i}`, `wavecode_${i}_`], [`wave ${i} init`, `wave_${i}_init`],
    [`wave ${i} frame`, `wave_${i}_per_frame`], [`wave ${i} point`, `wave_${i}_per_point`]);
}
for (const i of [0, 1, 2, 3]) {
  SECTIONS.push([`shape ${i}`, `shapecode_${i}_`], [`shape ${i} init`, `shape_${i}_init`],
    [`shape ${i} frame`, `shape_${i}_per_frame`]);
}
SECTIONS.push(["init", "per_frame_init_"], ["frame", "per_frame_"], ["pixel", "per_pixel_"],
  ["warp", "warp_"], ["comp", "comp_"]);
const isSettings = (name) => /^(settings|(wave|shape) \d)$/.test(name);

function pack(text) {
  const found = new Map();
  let lines;
  for (const line of text.split(/\r?\n/)) {
    const name = HEADER.exec(line.trim())?.[1];
    if (name) {
      if (found.has(name)) throw new Error(`[${name}] appears twice`);
      found.set(name, lines = []);
    } else if (lines) lines.push(line.trimEnd());
    else if (line.trim()) throw new Error(`before the first section: ${line}`);
  }
  const out = ["[preset00]", "MILKDROP_PRESET_VERSION=201", "PSVERSION=3",
    `PSVERSION_WARP=${found.has("warp") ? 3 : 0}`, `PSVERSION_COMP=${found.has("comp") ? 3 : 0}`];
  for (const [name, prefix] of SECTIONS) {
    const code = found.get(name)?.filter((l) => l.trim());
    if (!code) continue;
    if (/^(wave|shape) \d$/.test(name)) out.push(`${prefix}enabled=1`);
    code.forEach((line, i) => {
      if (!isSettings(name)) out.push(`${prefix}${i + 1}=${SHADER[name] ? "`" : ""}${line}`);
      else if (/^\w+=/.test(line)) out.push(prefix + line);
      else throw new Error(`[${name}] needs key=value lines, not: ${line}`);
    });
  }
  return out.join("\n") + "\n";
}

function unpack(text) {
  const found = new Map(SECTIONS.map(([name]) => [name, []]));
  // Longer prefixes first, so that per_frame_init_ is not read as per_frame_.
  const prefixes = SECTIONS.slice(1).sort((a, b) => b[1].length - a[1].length);
  for (const line of text.split(/\r?\n/)) {
    const [, key, value] = /^(\w+)=(.*)$/.exec(line) ?? [];
    if (!key || /^(MILKDROP_PRESET_VERSION|PSVERSION\w*)$/i.test(key)) continue;
    const at = prefixes.find(([name, prefix]) => key.startsWith(prefix)
      && (isSettings(name) || /^\d+$/.test(key.slice(prefix.length))));
    if (!at) found.get("settings").push(line);
    else if (!isSettings(at[0])) found.get(at[0])[key.slice(at[1].length) - 1] = value.replace(/^`/, "");
    else if (key !== `${at[1]}enabled`) found.get(at[0]).push(line.slice(at[1].length));
    else if (value !== "1") found.get(at[0]).off = true;
  }
  return SECTIONS.filter(([name]) => found.get(name).length && !found.get(name.slice(0, 7).trim())?.off)
    .map(([name]) => `[${name}]\n${found.get(name).join("\n")}\n`).join("\n");
}

const [command, out, ...files] = process.argv.slice(2);
const convert = { pack, unpack }[command];
if (!convert || !files.length) {
  console.error("usage: milk.mjs pack|unpack <out-dir> <file>...");
  process.exit(2);
}
mkdirSync(out, { recursive: true });
for (const file of files) {
  const name = basename(file).replace(/\.(txt|milk)$/, "");
  try {
    writeFileSync(join(out, name + (command === "pack" ? ".milk" : ".txt")), convert(readFileSync(file, "utf8")));
  } catch (e) {
    console.error(`${file}: ${e.message}`);
    process.exitCode = 1;
  }
}
const index = join(out, "index.json");
if (command === "pack" && existsSync(index)) {
  const names = readdirSync(out).filter((f) => f.endsWith(".milk")).map((f) => f.slice(0, -5)).sort();
  writeFileSync(index, JSON.stringify(names, null, 2) + "\n");
}
