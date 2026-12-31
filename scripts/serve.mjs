// Serves web/ on localhost. Usage: node scripts/serve.mjs [port]
import { createServer } from "node:http";
import { readFile } from "node:fs/promises";
import { extname, join, normalize } from "node:path";

const root = join(import.meta.dirname, "../web");
// the same headers as the published page sends with every file
const [headers] = (await readFile(join(root, "_headers"), "utf8")).split("\n\n");
const extra = Object.fromEntries([...headers.matchAll(/^\s+([\w-]+): (.+)$/gm)].map(([, key, value]) => [key, value]));
const types = { ".html": "text/html", ".css": "text/css", ".webp": "image/webp", ".js": "text/javascript", ".json": "application/json", ".wasm": "application/wasm" };

export function serve(port = 0) {
  const server = createServer(async (req, res) => {
    try {
      const path = normalize(decodeURIComponent(new URL(req.url, "http://x").pathname));
      const file = path === "/" ? "/index.html" : path;
      const body = await readFile(join(root, file));
      res.writeHead(200, { "content-type": types[extname(file)] ?? "application/octet-stream", "cache-control": "no-store", ...extra });
      res.end(body);
    } catch {
      res.writeHead(404).end();
    }
  });
  return new Promise((done, fail) => server.on("error", fail).listen(port, "127.0.0.1", () => done(server)));
}

if (process.argv[1] === import.meta.filename) {
  const server = await serve(Number(process.argv[2] ?? 8080));
  console.log(`http://localhost:${server.address().port}/`);
}
