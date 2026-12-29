// Starts the page in headless Chromium with software WebGPU, plays each bundled
// preset, and fails if the page reports an error or the picture is blank.
//
// Usage: node scripts/check-web.mjs [screenshot-dir] [address]
// Give an address to test the published page instead of the local one.
// Set CHROME to a Chromium that has SwiftShader's WebGPU, such as Playwright's.
import { spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { serve } from "./serve.mjs";

const outDir = process.argv[2] ?? "out/web";
const address = process.argv[3];
const profile = mkdtempSync(join(tmpdir(), "milkdroxide-"));
const server = await serve();
const chrome = spawn(process.env.CHROME ?? "chromium", [
  "--headless=new", "--remote-debugging-port=0", `--user-data-dir=${profile}`, "--no-first-run",
  "--enable-unsafe-webgpu", "--enable-unsafe-swiftshader", "--use-webgpu-adapter=swiftshader",
  // without software Vulkan, Chromium cannot show a WebGPU canvas here
  "--use-angle=swiftshader", "--use-vulkan=swiftshader", "--enable-features=Vulkan",
  // a beeping input, and permission without asking
  "--use-fake-device-for-media-stream", "--use-fake-ui-for-media-stream=display-media-type=browser",
  "--window-size=640,560", "about:blank",
], { stdio: ["ignore", "ignore", "pipe"] });

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let failed = false;
try {
  const port = await new Promise((done, fail) => {
    let log = "";
    chrome.on("error", fail);
    chrome.on("exit", () => fail(new Error(`Chromium exited:\n${log}`)));
    chrome.stderr.on("data", (d) => {
      log += d;
      const m = log.match(/DevTools listening on ws:\/\/[^:]+:(\d+)/);
      if (m) done(m[1]);
    });
    setTimeout(() => fail(new Error("Chromium did not start")), 15_000).unref();
  });
  const pages = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
  const ws = new WebSocket(pages.find((p) => p.type === "page").webSocketDebuggerUrl);
  await new Promise((done, fail) => { ws.onopen = done; ws.onerror = fail; });
  const waiting = new Map();
  const problems = [];
  // Chromium reports this whenever a page asks to share a tab
  const harmless = /^Permissions policy violation: camera is not allowed/;
  let id = 0;
  ws.onmessage = ({ data }) => {
    const m = JSON.parse(data);
    if (m.id) waiting.get(m.id)?.(m);
    if (m.method === "Runtime.exceptionThrown") problems.push(m.params.exceptionDetails.exception?.description);
    if (m.method === "Runtime.consoleAPICalled" && m.params.type === "error") problems.push(m.params.args.map((a) => a.value).join(" "));
    if (m.method === "Log.entryAdded" && m.params.entry.level === "error" && !harmless.test(m.params.entry.text)) problems.push(m.params.entry.text);
  };
  const send = (method, params = {}) => new Promise((done, fail) => {
    waiting.set(++id, (m) => (m.error ? fail(new Error(m.error.message)) : done(m.result)));
    ws.send(JSON.stringify({ id, method, params }));
  });
  const run = async (expression) => (await send("Runtime.evaluate", { expression, userGesture: true, awaitPromise: true, returnByValue: true })).result.value;
  await Promise.all([send("Runtime.enable"), send("Log.enable"), send("Page.enable")]);
  const url = new URL("/?seed=1&every=1", address ?? `http://127.0.0.1:${server.address().port}`).href;

  const until = async (test, what, ms = 20_000) => {
    for (const end = Date.now() + ms; Date.now() < end; await sleep(100)) {
      if (await run(test)) return;
      const error = await run("document.body.dataset.error");
      if (error) problems.push(error);
      if (problems.length) throw new Error(problems.join("\n"));
    }
    throw new Error(`timed out waiting for ${what}: ${await run("document.body.innerText")}`);
  };

  mkdirSync(outDir, { recursive: true });
  // as in a browser without WebGPU, then on a computer without a usable GPU
  for (const [name, source, reason] of [
    ["No WebGPU", `Object.defineProperty(Navigator.prototype, "gpu", { get: () => undefined })`, "turned off in this browser"],
    ["No GPU", `GPU.prototype.requestAdapter = async () => null`, "no graphics hardware"],
  ]) {
    const { identifier } = await send("Page.addScriptToEvaluateOnNewDocument", { source });
    await send("Page.navigate", { url });
    await until(`document.getElementById("unsupported")?.checkVisibility() && document.getElementById("start").hidden
      && document.getElementById("reason").textContent.includes("${reason}")`, `the error page for ${name}`);
    const { data } = await send("Page.captureScreenshot", { format: "png" });
    writeFileSync(join(outDir, `${name}.png`), Buffer.from(data, "base64"));
    await send("Page.removeScriptToEvaluateOnNewDocument", { identifier });
    console.log(`${name}: explained`);
  }

  await send("Page.navigate", { url });
  await until(`document.readyState === "complete"`, "the page");
  await run(`document.getElementById("auto").checked = false; document.getElementById("go").click()`);

  for (const name of JSON.parse(readFileSync(new URL("../web/presets/index.json", import.meta.url)))) {
    await until(`document.body.dataset.frames > 0`, "the first frame");
    await run(`{ const s = document.getElementById("presets"); s.value = ${JSON.stringify(name)};
      s.dispatchEvent(new Event("change")); document.body.dataset.goal = +document.body.dataset.frames + 15; }`);
    await until(`document.body.dataset.playing === ${JSON.stringify(name)} && +document.body.dataset.frames > +document.body.dataset.goal`, `${name} to play`, 60_000);
    const { data } = await send("Page.captureScreenshot", { format: "png" });
    writeFileSync(join(outDir, `${name}.png`), Buffer.from(data, "base64"));
    // decode in the page, away from the toolbar at the bottom
    const lit = await run(`(async () => {
      const image = await createImageBitmap(new Blob([Uint8Array.from(atob("${data}"), (c) => c.charCodeAt(0))]));
      const context = new OffscreenCanvas(image.width, image.height).getContext("2d");
      context.drawImage(image, 0, 0);
      const { data } = context.getImageData(0, 0, image.width, image.height * 0.7 | 0);
      let n = 0;
      for (let i = 0; i < data.length; i += 4) n += Math.max(data[i], data[i + 1], data[i + 2]) > 60;
      return n / (data.length / 4);
    })()`);
    console.log(`${name}: ${(lit * 100).toFixed(1)}% of pixels lit`);
    const warnings = await run(`document.getElementById("status").textContent`);
    if (warnings) throw new Error(`${name}: ${warnings}`);
    if (!(lit > 0.01)) throw new Error(`${name} is blank`);
  }

  await run(`document.getElementById("enhanced").click(); document.body.dataset.goal = +document.body.dataset.frames + 10`);
  await until(`+document.body.dataset.frames > +document.body.dataset.goal`, "Enhanced mode to draw");
  console.log("Enhanced mode: draws");
  // on an ordinary screen, then as if on an HDR one
  for (const [name, set] of [["Glow", ""], ["HDR glow", `Object.defineProperty(MediaQueryList.prototype, "matches", { get: () => true });`]]) {
    await run(`${set} { const g = document.getElementById("glow"); g.checked = true; g.dispatchEvent(new Event("change")); }
      document.body.dataset.goal = +document.body.dataset.frames + 10`);
    await until(`+document.body.dataset.frames > +document.body.dataset.goal`, `${name} to draw`);
    const { data } = await send("Page.captureScreenshot", { format: "png" });
    writeFileSync(join(outDir, `${name}.png`), Buffer.from(data, "base64"));
    console.log(`${name}: draws`);
  }

  // drop a preset that needs an image, then the image, as a person would
  const drop = (make) => run(`(async () => {
    const files = new DataTransfer();
    files.items.add(await (${make})());
    dispatchEvent(new DragEvent("drop", { dataTransfer: files, cancelable: true }));
  })()`);
  await drop(`() => new File([[
    "MILKDROP_PRESET_VERSION=201", "comp_1=sampler sampler_leaf;",
    "comp_2=shader_body { ret = tex2D(sampler_leaf, uv).xyz; }"].join("\\n")], "needs-leaf.milk")`);
  await until(`document.getElementById("status").textContent.endsWith("page: leaf")`, "the missing image to be named");
  await drop(`async () => {
    const canvas = new OffscreenCanvas(4, 4);
    canvas.getContext("2d").fillRect(0, 0, 4, 4);
    return new File([await canvas.convertToBlob()], "Leaf.png", { type: "image/png" });
  }`);
  await until(`document.getElementById("status").textContent === ""`, "the image to be accepted");
  console.log("dropped preset and image: accepted");

  // as on a phone, where the browser cannot share
  await run(`navigator.mediaDevices.getDisplayMedia = undefined; document.getElementById("input").click()`);
  await until(`!document.getElementById("stop").hidden`, "the input to connect");
  await run(`document.getElementById("stop").click()`);
  await until(`document.getElementById("share").hidden && !document.getElementById("input").hidden`, "sharing to be hidden");
  await run(`delete navigator.mediaDevices.getDisplayMedia; document.getElementById("input").click()`);
  await until(`!document.getElementById("stop").hidden`, "the input to connect again");
  await run(`document.getElementById("stop").click()`);
  console.log("without sharing: button hidden");

  for (const [button, name] of [["input", "input"], ["share", "shared sound"]]) {
    await run(`delete document.body.dataset.heard; document.getElementById("${button}").click()`);
    await until(`!document.getElementById("stop").hidden`, `${name} to connect`);
    await until(`document.body.dataset.heard`, `${name} to be heard`);
    await run(`document.getElementById("stop").click()`);
    await until(`!document.getElementById("${button}").hidden`, `${name} to stop`);
    console.log(`${name}: heard`);
  }

  await run(`document.getElementById("auto").checked = true`);
  await until(`document.body.dataset.playing !== "needs-leaf"`, "the preset to change by itself");
  console.log("automatic change: works");
  if (problems.length) throw new Error(problems.join("\n"));
} catch (e) {
  console.error(`FAILED: ${e.message}`);
  failed = true;
}
const gone = new Promise((r) => chrome.once("exit", r));
chrome.kill();
await Promise.race([gone, sleep(3000)]);
server.close();
// Chromium's helper processes can still be writing here for a moment
for (let tries = 20; ; await sleep(250)) {
  try {
    rmSync(profile, { recursive: true, force: true });
    break;
  } catch (e) {
    if (!--tries) {
      console.warn(`could not delete ${profile}: ${e.message}`);
      break;
    }
  }
}
process.exit(failed ? 1 : 0);
