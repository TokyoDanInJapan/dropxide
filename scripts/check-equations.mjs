// Run this through check-equations.sh, which builds what it needs.
import { readFileSync } from "node:fs";
import { basename } from "node:path";
import { createRequire } from "node:module";

const { hostile, play, snippets } = createRequire(import.meta.url)("../target/equations/equations.js");
const args = process.argv.slice(2);
const frames = args[0]?.startsWith("--frames=") ? +args.shift().split("=")[1] : 60;
const total = [0, 0];
const wrong = await snippets();
if (wrong) {
  console.log(`FAILED: ${wrong}`);
  process.exit(1);
}
hostile();
let failed = 0;
for (const path of args) {
  const name = basename(path);
  try {
    const [before, after, compiling, wrong] = await play(readFileSync(path, "latin1"), frames);
    if (wrong >= 0) throw new Error(`frame ${wrong} differs`);
    total[0] += before;
    total[1] += after;
    console.log(`${before.toFixed(2)} -> ${after.toFixed(2)} ms per frame, compiled in ${compiling.toFixed(0)} ms: ${name}`);
  } catch (e) {
    failed++;
    console.log(`FAILED: ${name}: ${e?.message ?? e}`);
  }
}
const n = args.length - failed;
console.log(`${n} presets match, ${failed} do not. Mean ${(total[0] / n).toFixed(2)} -> ${(total[1] / n).toFixed(2)} ms per frame.`);
process.exitCode = failed ? 1 : 0;
