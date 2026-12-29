// Starts the page in headless Chromium with software WebGPU, plays each bundled
// preset, and fails if the page reports an error or the picture is blank.
//
// Usage: node scripts/check-web.mjs [screenshot-dir] [address]
// Give an address to test the published page instead of the local one.
// Set CHROME to a Chromium that has SwiftShader's WebGPU, such as Playwright's.
import { spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import ja from "../web/ja.js";
import { serve } from "./serve.mjs";

// Every text in the scripts needs a Japanese one, and every Japanese one needs a use.
{
  const root = join(import.meta.dirname, "..");
  const files = [...readdirSync(join(root, "web")).filter((name) => /\.(js|html)$/.test(name) && name !== "ja.js").map((name) => `web/${name}`), "crates/web/src/lib.rs"];
  const source = files.map((name) => readFileSync(join(root, name), "utf8")).join("\n").replace(/\s+/g, " ");
  const untranslated = [...source.matchAll(/\bt\(("(?:[^"\\]|\\.)*")/g)].map(([, text]) => JSON.parse(text)).filter((text) => !Object.hasOwn(ja, text));
  const unused = Object.keys(ja).filter((text) => {
    // as a whole string or a whole piece of the page, and with the value left open for Rust
    const exact = text.replace(/\{0\}$/, "").replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    return !new RegExp(`[>"] ?${exact} ?[<"{]`).test(source);
  });
  // a translation must use the same values
  const values = (text) => [...text.matchAll(/\{\d\}/g)].map(([value]) => value).sort().join();
  const uneven = Object.keys(ja).filter((text) => values(text) !== values(ja[text]));
  for (const [what, texts] of Object.entries({ "no Japanese for": untranslated, "Japanese that nothing uses": unused, "different values in": uneven })) {
    if (!texts.length) continue;
    console.error(`FAILED: web/ja.js: ${what}:\n${texts.join("\n")}`);
    process.exit(1);
  }
}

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

// a WAV file of `seconds` without sound
function silence(seconds) {
  const wave = Buffer.alloc(44 + seconds * 8000, 128);
  wave.write("RIFF");
  wave.writeUInt32LE(wave.length - 8, 4);
  wave.write("WAVEfmt ", 8);
  wave.writeUInt32LE(16, 16);
  wave.writeUInt16LE(1, 20); // uncompressed
  wave.writeUInt16LE(1, 22); // mono
  wave.writeUInt32LE(8000, 24);
  wave.writeUInt32LE(8000, 28);
  wave.writeUInt16LE(1, 32);
  wave.writeUInt16LE(8, 34);
  wave.write("data", 36);
  wave.writeUInt32LE(seconds * 8000, 40);
  return wave;
}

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
  let asked; // answers what the page asks other sites for
  ws.onmessage = ({ data }) => {
    const m = JSON.parse(data);
    if (m.id) {
      waiting.get(m.id)?.(m);
      waiting.delete(m.id);
    }
    if (m.method === "Fetch.requestPaused") asked(m.params);
    if (m.method === "Runtime.exceptionThrown") problems.push(m.params.exceptionDetails.exception?.description);
    if (m.method === "Runtime.consoleAPICalled" && m.params.type === "error") problems.push(m.params.args.map((a) => a.value).join(" "));
    if (m.method === "Log.entryAdded" && m.params.entry.level === "error" && !harmless.test(m.params.entry.text)) problems.push(m.params.entry.text);
  };
  // without this, the script would wait for ever for answers from a browser that has gone
  ws.onclose = () => {
    for (const answer of waiting.values()) answer({ error: { message: "Chromium stopped" } });
  };
  const send = (method, params = {}) => new Promise((done, fail) => {
    waiting.set(++id, (m) => (m.error ? fail(new Error(m.error.message)) : done(m.result)));
    ws.send(JSON.stringify({ id, method, params }));
  });
  const run = async (expression) => {
    const { result, exceptionDetails: wrong } = await send("Runtime.evaluate", { expression, userGesture: true, awaitPromise: true, returnByValue: true });
    if (wrong) throw new Error(`${wrong.exception?.description ?? wrong.text}\nin ${expression}`);
    return result.value;
  };
  await Promise.all([send("Runtime.enable"), send("Log.enable"), send("Page.enable")]);
  const url = new URL("/?seed=1&every=1&classic&lang=en", address ?? `http://127.0.0.1:${server.address().port}`).href;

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
  const shoot = async (name) => {
    const { data } = await send("Page.captureScreenshot", { format: "png" });
    writeFileSync(join(outDir, `${name}.png`), Buffer.from(data, "base64"));
    return data;
  };
  // as in a browser without WebGPU, then on a computer without a usable GPU
  for (const [name, source, reason] of [
    ["No WebGPU", `Object.defineProperty(Navigator.prototype, "gpu", { get: () => undefined })`, "turned off in this browser"],
    ["No GPU", `GPU.prototype.requestAdapter = async () => null`, "no graphics hardware"],
  ]) {
    const { identifier } = await send("Page.addScriptToEvaluateOnNewDocument", { source });
    await send("Page.navigate", { url });
    await until(`document.getElementById("unsupported")?.checkVisibility() && document.getElementById("start").hidden
      && document.getElementById("reason").textContent.includes("${reason}")`, `the error page for ${name}`);
    await shoot(name);
    await send("Page.removeScriptToEvaluateOnNewDocument", { identifier });
    console.log(`${name}: explained`);
  }

  await send("Page.navigate", { url });
  await until(`document.readyState === "complete"`, "the page");
  await run(`document.getElementById("auto").click(); document.getElementById("go").click()`);
  const click = (id) => run(`document.getElementById("${id}").click()`);
  const press = (key) => run(`document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "${key}", bubbles: true, cancelable: true }))`);

  for (const name of JSON.parse(readFileSync(new URL("../web/presets/index.json", import.meta.url)))) {
    await until(`document.body.dataset.frames > 0`, "the first frame");
    await run(`document.querySelector(${JSON.stringify(`[data-preset="${name}"]`)}).click()`);
    await until(`document.body.dataset.playing === ${JSON.stringify(name)}`, `${name} to play`, 60_000);
    // the last preset takes 1.7 seconds to go, and a frame counts for 0.1 seconds at most
    const [frame] = await Promise.all([run(`+document.body.dataset.frames`), sleep(1800)]);
    await until(`+document.body.dataset.frames > ${frame + 18}`, `${name} to replace the last preset`);
    // some presets start dark and take a few seconds to brighten
    let lit = 0;
    for (const end = Date.now() + 20_000; !(lit > 0.01) && Date.now() < end; await sleep(100)) {
      const data = await shoot(name);
      // decode in the page, away from the toolbar at the bottom
      lit = await run(`(async () => {
        const image = await createImageBitmap(new Blob([Uint8Array.from(atob("${data}"), (c) => c.charCodeAt(0))]));
        const context = new OffscreenCanvas(image.width, image.height).getContext("2d");
        context.drawImage(image, 0, 0);
        const { data } = context.getImageData(0, 0, image.width, image.height * 0.7 | 0);
        let n = 0;
        for (let i = 0; i < data.length; i += 4) n += Math.max(data[i], data[i + 1], data[i + 2]) > 60;
        return n / (data.length / 4);
      })()`);
    }
    console.log(`${name}: ${(lit * 100).toFixed(1)}% of pixels lit`);
    const warnings = await run(`document.body.dataset.warnings`);
    if (warnings) throw new Error(`${name}: ${warnings}`);
    if (!(lit > 0.01)) throw new Error(`${name} is blank`);
  }

  if (await run(`document.getElementById("enhanced").checked`)) throw new Error("the address did not choose Classic");
  await run(`document.getElementById("enhanced").click(); document.body.dataset.goal = +document.body.dataset.frames + 10`);
  await until(`+document.body.dataset.frames > +document.body.dataset.goal`, "Enhanced mode to draw");
  console.log("Enhanced mode: draws");
  // it is slow without a graphics card
  await click("enhanced");
  // on an ordinary screen, then as if on an HDR one
  for (const [name, set] of [["Glow", ""], ["HDR glow", `Object.defineProperty(MediaQueryList.prototype, "matches", { get: () => true });`]]) {
    await run(`${set} { const g = document.getElementById("glow"); g.checked = true; g.dispatchEvent(new Event("change")); }
      document.body.dataset.goal = +document.body.dataset.frames + 10`);
    await until(`+document.body.dataset.frames > +document.body.dataset.goal`, `${name} to draw`);
    await shoot(name);
    console.log(`${name}: draws`);
  }

  // the list of presets: pictures, search, favourites, and going back and forward
  await press("l");
  await until(`document.getElementById("presets-panel").checkVisibility() && document.querySelector(".card[aria-current] img")?.naturalWidth`, "the list of presets");
  const missing = await run(`(async () => {
    const pictures = [...document.querySelectorAll(".card")].map(async (card) => {
      const answer = await fetch(\`thumbnails/\${encodeURIComponent(card.dataset.preset)}.webp\`);
      return answer.ok ? "" : card.dataset.preset;
    });
    return (await Promise.all(pictures)).filter(Boolean).join(", ");
  })()`);
  if (missing) throw new Error(`run scripts/make-thumbnails.sh: no picture of ${missing}`);
  const listed = `[...document.querySelectorAll("#presets li")].filter((row) => row.checkVisibility()).length`;
  const search = (text) => run(`{ const s = document.getElementById("search"); s.value = "${text}"; s.dispatchEvent(new Event("input")); }`);
  await search("rainy WIN");
  await until(`${listed} === 1`, "the search to find one preset");
  await run(`document.querySelector("#presets li:not([hidden]) .star").click()`);
  await search("");
  await click("only-favourites");
  await until(`${listed} === 1`, "the list to show only the favourite");
  // taking the last star away leaves the keyboard somewhere useful
  await run(`document.querySelector("#presets .star").focus(); document.activeElement.click()`);
  await until(`${listed} === 0 && document.activeElement.id === "only-favourites"`, "the list to have no favourites");
  await click("only-favourites");
  await run(`document.querySelector("#presets .star").click()`);
  // only one preset is marked as current, even if the list left out the last one
  await run(`document.querySelectorAll("#presets .card")[1].click()`);
  await search("rainy WIN");
  await click("next-preset");
  await search("");
  if (await run(`document.querySelectorAll("#presets [aria-current]").length`) !== 1) throw new Error("not exactly one preset is marked as current");
  await until(`document.body.dataset.playing === document.querySelector("#presets [aria-current]").dataset.preset`, "the marked preset to play");
  const before = await run(`document.body.dataset.playing`);
  await click("next-preset");
  await until(`document.body.dataset.playing !== ${JSON.stringify(before)}`, "the next preset");
  await click("previous-preset");
  await until(`document.body.dataset.playing === ${JSON.stringify(before)}`, "the previous preset");
  await press("Escape");
  await until(`!document.getElementById("presets-panel").checkVisibility()`, "the list to close");
  console.log("list of presets: works");

  // a frame rate limit
  const setLimit = (fps) => run(`{ const l = document.getElementById("limit"); l.value = "${fps}"; l.dispatchEvent(new Event("change")); }`);
  if (await run(`document.body.dataset.limit`) !== "Infinity") throw new Error("a built-in preset has a frame rate limit");
  await setLimit(30);
  const drawn = await run(`(async () => {
    const [frames, start] = [+document.body.dataset.frames, performance.now()];
    await new Promise((done) => setTimeout(done, 2000));
    return (document.body.dataset.frames - frames) / (performance.now() - start) * 1000;
  })()`);
  if (!(drawn > 0 && drawn < 32)) throw new Error(`drew ${drawn} frames per second with a limit of 30`);
  await setLimit("");
  console.log(`frame rate limit of 30: draws ${drawn.toFixed(1)}`);

  // presets from GitHub, which these answers stand in for
  const milk = ["MILKDROP_PRESET_VERSION=201", "comp_1=sampler sampler_bark;",
    "comp_2=shader_body { ret = tex2D(sampler_bark, uv).xyz + 0.2; }"].join("\n");
  const tree = (...paths) => JSON.stringify({ tree: paths.map((path) => ({ path, type: "blob" })) });
  const answers = {
    "api.github.com/repos/someone/some-pack/git/trees/HEAD": tree("README.md", "A/One.milk", "B/Two #2.milk"),
    "api.github.com/repos/someone/MilkDroxide/git/trees/HEAD": tree("Same name.milk"),
    "raw.githubusercontent.com/someone/MilkDroxide/HEAD/Same%20name.milk": milk,
    "api.github.com/repos/projectM-visualizer/presets-milkdrop-texture-pack/git/trees/HEAD": tree("textures/Bark.png"),
    "raw.githubusercontent.com/someone/some-pack/HEAD/A/One.milk": milk,
    "raw.githubusercontent.com/someone/some-pack/HEAD/B/Two%20%232.milk": milk,
    "raw.githubusercontent.com/someone/other/main/Three.milk": milk,
    "raw.githubusercontent.com/projectM-visualizer/presets-milkdrop-texture-pack/HEAD/textures/Bark.png":
      Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==", "base64"),
  };
  asked = ({ requestId, request }) => {
    const { host, pathname } = new URL(request.url);
    const answer = answers[host + pathname];
    if (answer === undefined) problems.push(`the page asked for ${request.url}`);
    send("Fetch.fulfillRequest", {
      requestId, responseCode: answer === undefined ? 404 : 200, body: Buffer.from(answer ?? "").toString("base64"),
      responseHeaders: [{ name: "Access-Control-Allow-Origin", value: "*" }],
    });
  };
  // from here on, because the page can choose one of these presets again by itself
  await send("Fetch.enable", { patterns: [{ urlPattern: "https://api.github.com/*" }, { urlPattern: "https://raw.githubusercontent.com/*" }] });
  const dropLink = (link) => run(`{
    const data = new DataTransfer();
    data.setData("text/uri-list", "${link}");
    dispatchEvent(new DragEvent("drop", { dataTransfer: data, cancelable: true }));
  }`);
  await dropLink("https://github.com/someone/some-pack");
  const inPack = `document.body.dataset.playing.startsWith("https://raw.githubusercontent.com/someone/some-pack/")`;
  await until(inPack, "a preset from the pack");
  if (await run(`document.body.dataset.limit`) !== "60") throw new Error("the added preset has no frame rate limit");
  await until(`document.body.dataset.warnings === ""`, "its image to be found");
  await press("l");
  await until(`${listed} === 2`, "the list to show only the pack");
  // names in full, one to a row
  if (await run(`document.querySelector("#presets li").offsetWidth < 200`)) throw new Error("the pack's names are squeezed");
  const first = await run(`document.body.dataset.playing`);
  await click("next-preset");
  await until(`document.body.dataset.playing !== "${first}" && ${inPack}`, "the other preset in the pack");
  await click("get-presets");
  await shoot("Add presets");
  await run(`document.querySelector('[data-pack="https://github.com/someone/some-pack"]').focus(); document.activeElement.click()`);
  if (await run(`document.activeElement.id`) !== "address") throw new Error("removing a pack loses the keyboard's place");
  await click("get-presets");
  await until(`${listed} > 2 && document.getElementById("pack").hidden`, "the pack to go");
  // going back from a preset that has gone
  const gone = await run(`document.body.dataset.playing`);
  await click("next-preset");
  await until(`document.body.dataset.playing !== ${JSON.stringify(gone)}`, "a preset after the pack has gone");
  await click("previous-preset");
  await until(`!${inPack}`, "a preset from before the pack");
  // a pack with the name of the built-in one
  await dropLink("https://github.com/someone/MilkDroxide");
  await until(`document.body.dataset.playing.includes("/someone/MilkDroxide/") && document.body.dataset.limit === "60"`, "a pack with a name in use");
  await run(`document.querySelector('[data-pack="https://github.com/someone/MilkDroxide"]').click()`);
  await until(`${listed} > 2`, "the built-in presets to stay");
  await press("Escape");
  await dropLink("https://github.com/someone/other/blob/main/Three.milk");
  await until(`document.body.dataset.playing.endsWith("/someone/other/main/Three.milk")`, "a single preset from GitHub");
  await dropLink("https://example.com/pack");
  await until(`document.getElementById("status").textContent.includes("only from addresses on github.com")`, "other addresses to be refused");
  console.log("presets from GitHub: work");

  // a list of two short tones, and a file that is not music
  await run(`{
    const tone = (hertz, seconds) => {
      const n = 8000 * seconds;
      const wave = new DataView(new ArrayBuffer(44 + n * 2));
      [..."RIFF"].forEach((c, i) => wave.setUint8(i, c.charCodeAt(0)));
      wave.setUint32(4, 36 + n * 2, true);
      [..."WAVEfmt "].forEach((c, i) => wave.setUint8(8 + i, c.charCodeAt(0)));
      wave.setUint32(16, 16, true); wave.setUint16(20, 1, true); wave.setUint16(22, 1, true);
      wave.setUint32(24, 8000, true); wave.setUint32(28, 16000, true); wave.setUint16(32, 2, true); wave.setUint16(34, 16, true);
      [..."data"].forEach((c, i) => wave.setUint8(36 + i, c.charCodeAt(0)));
      wave.setUint32(40, n * 2, true);
      for (let i = 0; i < n; i++) wave.setInt16(44 + i * 2, 9000 * Math.sin(i * hertz * 2 * Math.PI / 8000), true);
      return wave;
    };
    const files = new DataTransfer();
    files.items.add(new File([tone(220, 60)], "First.wav", { type: "audio/wav" }));
    files.items.add(new File(["not music"], "Broken.mp3", { type: "audio/mpeg" }));
    files.items.add(new File([tone(330, 2)], "Second.wav", { type: "audio/wav" }));
    const input = document.getElementById("music-files");
    input.files = files.files;
    input.dispatchEvent(new Event("change"));
  }`);
  const playing = (name) => `document.getElementById("track-name").textContent === "${name}" && document.getElementById("play").getAttribute("aria-label") === "Pause"`;
  await until(playing("First"), "the first track to play");
  await until(`document.body.dataset.heard`, "the music to be heard");
  await press(" ");
  await until(`document.getElementById("play").getAttribute("aria-label") === "Play"`, "the music to pause");
  await press(" ");
  await until(playing("First"), "the music to play again");
  await click("next-track");
  await until(playing("Second"), "the page to skip the broken file");
  if (await run(`document.querySelectorAll("#tracks .bad").length`) !== 1) throw new Error("the broken file is not marked");
  await until(playing("First"), "the list to start again after its last track");
  await press("m");
  await until(`document.getElementById("music-panel").checkVisibility()`, "the music panel");
  await shoot("Music panel");
  await run(`document.querySelector("#tracks li .icon").click()`);
  await until(playing("Second"), "the next track after removing one");
  await click("clear");
  await until(`document.getElementById("no-music").checkVisibility() && !document.querySelector("#tracks li")`, "the list to be empty");
  await press("Escape");
  console.log("music list: works");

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
  // the browser loads pictures only when the list is open
  await press("l");
  await until(`document.querySelector("[data-preset=needs-leaf] img")?.naturalWidth`, "the dropped preset to get a picture");
  await press("l");
  console.log("dropped preset and image: accepted");

  // drop a real folder with music in a folder of its own, and an album cover to leave out
  const folder = join(profile, "dropped");
  mkdirSync(join(folder, "Disc 1"), { recursive: true });
  for (const name of ["10 Last.wav", "2 First.wav"]) writeFileSync(join(folder, "Disc 1", name), silence(30));
  writeFileSync(join(folder, "cover.jpg"), "");
  for (const type of ["dragEnter", "dragOver", "drop"]) {
    await send("Input.dispatchDragEvent", { type, x: 200, y: 100, data: { items: [], files: [folder], dragOperationsMask: 1 } });
  }
  await until(`[...document.querySelectorAll("#tracks .name")].map((b) => b.textContent).join() === "2 First,10 Last"
    && document.getElementById("track-name").textContent === "2 First"`, "the dropped folder to play in order");
  await click("clear");
  console.log("dropped folder: plays");

  for (const [button, name] of [["input", "input"], ["share", "shared sound"]]) {
    await run(`delete document.body.dataset.heard; document.getElementById("${button}").click()`);
    await until(`!document.getElementById("live").hidden`, `${name} to connect`);
    await until(`document.body.dataset.heard`, `${name} to be heard`);
    await run(`document.getElementById("stop").click()`);
    await until(`document.getElementById("live").hidden`, `${name} to stop`);
    console.log(`${name}: heard`);
  }

  await click("auto");
  await until(`document.body.dataset.playing !== "needs-leaf"`, "the preset to change by itself");
  console.log("automatic change: works");

  // the page remembers. This time, as on a phone, where the browser cannot share
  await send("Page.addScriptToEvaluateOnNewDocument", { source: `delete MediaDevices.prototype.getDisplayMedia` });
  await send("Emulation.setDeviceMetricsOverride", { width: 390, height: 780, deviceScaleFactor: 1, mobile: true });
  await send("Page.navigate", { url });
  await until(`document.readyState === "complete" && document.getElementById("start").checkVisibility()`, "the page again");
  await shoot("Start on a phone");
  if (await run(`document.getElementById("start-share").checkVisibility()`)) throw new Error("the page offers sharing where it cannot work");
  await click("go");
  await until(`document.body.dataset.frames > 0`, "the first frame on a phone");
  if (!await run(`document.getElementById("glow").checked && document.querySelectorAll(".star[aria-pressed=true]").length === 1`)) {
    throw new Error("the page forgot its settings");
  }
  await press("l");
  await until(`document.querySelector(".card img")?.naturalWidth`, "the list on a phone");
  await shoot("Presets on a phone");
  if (await run(`document.documentElement.scrollWidth > innerWidth`)) throw new Error("the page is too wide for a phone");
  console.log("phone: works");

  // a pack from an earlier visit that GitHub does not give at first
  await run(`{
    const saved = JSON.parse(localStorage.getItem("milkdroxide"));
    Object.assign(saved, { packs: [{ name: "some-pack", url: "https://github.com/someone/some-pack" }], pack: "some-pack" });
    localStorage.setItem("milkdroxide", JSON.stringify(saved));
  }`);
  const { identifier } = await send("Page.addScriptToEvaluateOnNewDocument", {
    source: `{ const real = fetch; globalThis.fetch = (url, ...rest) => /github/.test(url) ? Promise.reject(new Error("offline")) : real(url, ...rest); globalThis.online = () => { globalThis.fetch = real; }; }`,
  });
  await send("Page.navigate", { url });
  await until(`document.readyState === "complete" && document.getElementById("start").checkVisibility()`, "the page without GitHub");
  await click("go");
  await until(`document.getElementById("status").textContent.includes("GitHub cannot be reached")`, "the pack to fail");
  await press("l");
  await until(`${listed} > 2`, "the other presets to be listed without the pack");
  await until(`document.body.dataset.playing`, "the first preset without the pack", 60_000);
  await run(`online()`);
  await dropLink("https://github.com/someone/some-pack");
  await until(`${inPack} && ${listed} === 2`, "the pack to load after all");
  await send("Page.removeScriptToEvaluateOnNewDocument", { identifier });
  console.log("pack that was out of reach: loads later");

  // a browser set to Japanese
  const { userAgent } = await send("Browser.getVersion");
  await send("Emulation.setUserAgentOverride", { userAgent, acceptLanguage: "ja,en" });
  await send("Page.navigate", { url: url.replace("&lang=en", "") });
  await until(`document.readyState === "complete" && document.documentElement.lang === "ja" && document.getElementById("go").textContent === "音楽なしで始める"`, "the page in Japanese");
  await shoot("Japanese start");
  await run(`[...document.querySelectorAll("#start .language")][0].click()`);
  await until(`document.documentElement.lang === "en-GB" && document.getElementById("go").textContent === "Start without music"`, "the page to change to English");
  await run(`document.querySelector("#start .language").click()`);
  await click("go");
  await until(`document.body.dataset.playing`, "a preset in Japanese", 60_000);
  await run(`{
    const files = new DataTransfer();
    files.items.add(new File([Uint8Array.from(atob("${silence(30).toString("base64")}"), (c) => c.charCodeAt(0))], "曲.wav", { type: "audio/wav" }));
    const input = document.getElementById("music-files");
    input.files = files.files;
    input.dispatchEvent(new Event("change"));
  }`);
  const playsIn = (label) => `document.getElementById("track-name").textContent === "曲" && document.getElementById("play").getAttribute("aria-label") === "${label}"`;
  await until(playsIn("一時停止"), "music in Japanese");
  // what is still in English, apart from names and keys
  const english = await run(`(() => {
    const found = [];
    const look = (text) => { if (/[a-z]{2}/i.test(text) && !/[\\u3040-\\u30ff\\u4e00-\\u9fff]/.test(text)) found.push(text.trim()); };
    const skip = "kbd, code, #presets, #preset-name, #packs strong, #status, [lang=en], #inputs, #reason";
    const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    while (walker.nextNode()) {
      if (!walker.currentNode.parentElement.closest(skip + ", script, h1")) look(walker.currentNode.data);
    }
    for (const name of ["title", "aria-label", "placeholder"]) {
      for (const element of document.querySelectorAll("[" + name + "]")) if (!element.closest("#preset-name, .card")) look(element.getAttribute(name));
    }
    return found.filter((text) => !["MilkDroxide", "some-pack"].includes(text) && !text.startsWith("https://")).join("\\n");
  })()`);
  if (english) throw new Error(`still in English on the Japanese page:\n${english}`);
  for (const [key, name] of [["m", "music"], ["l", "presets"], ["s", "settings"]]) {
    await press(key);
    await until(`document.getElementById("${name}-panel").checkVisibility()`, `the ${name} panel in Japanese`);
    await shoot(`Japanese ${name}`);
    if (await run(`document.documentElement.scrollWidth > innerWidth || document.querySelector("#${name}-panel .body:not([hidden])").scrollWidth > innerWidth`)) throw new Error(`the Japanese ${name} panel is too wide`);
  }
  await press("l");
  await click("get-presets");
  await shoot("Japanese add presets");
  await click("get-presets");
  await search("ｒａｉｎｙ　ｗｉｎ");
  await run(`{ const pack = document.getElementById("pack"); pack.value = ""; pack.dispatchEvent(new Event("change")); }`);
  await until(`${listed} === 1`, "a search in wide letters");
  await search("");
  await drop(`() => new File([[
    "MILKDROP_PRESET_VERSION=201", "comp_1=sampler sampler_twig;",
    "comp_2=shader_body { ret = tex2D(sampler_twig, uv).xyz; }"].join("\\n")], "needs-twig.milk")`);
  await until(`document.getElementById("status").textContent === "このプリセットには画像が必要です。次の画像をページにドロップしてください：twig"`, "a warning in Japanese");
  // the music plays on through a change of language, which the browser remembers
  await run(`{ const l = document.getElementById("language"); l.value = "en"; l.dispatchEvent(new Event("change")); }`);
  await until(`${playsIn("Pause")} && document.getElementById("count").textContent === "1 track" && document.querySelector("#presets .star").title === "Favourite"`, "everything to change to English");
  await send("Page.navigate", { url: url.replace("&lang=en", "") });
  await until(`document.readyState === "complete" && document.documentElement.lang === "en-GB" && document.getElementById("go").textContent === "Start without music"`, "the page to remember English");
  console.log("Japanese: works");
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
