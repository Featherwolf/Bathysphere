// SPDX-License-Identifier: MIT
/**
 * The test web server: serves dist/, the harness and a page with the web UI's CSP (SPEC §8.1), and
 * /media/<id>?u=<ref> with re-encoded-image stand-ins from test/media/img.
 */
import { createServer, type IncomingMessage, type ServerResponse } from "node:http";
import { existsSync, readFileSync } from "node:fs";
import type { AddressInfo } from "node:net";
import { extname, join, normalize } from "node:path";
import { PKG } from "../paths.js";

/** Origin the tests serve video from (through Playwright routing): the "@steam-media" stand-in. */
export const VIDEO_ORIGIN = "https://video.example.test";

/**
 * §8.1: the CSP hostd sends with `/` and `/app/*`. `relax` adds what DASH playback through MSE
 * would need in the web UI (not in the spec as of v1.1): the video host in `connect-src` (fetching
 * the manifest and segments) and `blob:` in `media-src` (the MediaSource object URL).
 */
export function webCsp(relax: { connect?: string; media?: string } = {}): string {
  return [
    "default-src 'none'",
    "script-src 'self'",
    "style-src 'self'",
    "img-src 'self' blob:",
    `media-src ${VIDEO_ORIGIN}${relax.media ? ` ${relax.media}` : ""}`,
    `connect-src 'self'${relax.connect ? ` ${relax.connect}` : ""}`,
    "font-src 'self'",
    "base-uri 'none'",
    "form-action 'none'",
    "frame-ancestors 'none'",
  ].join("; ");
}

const TYPES: Record<string, string> = {
  ".js": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".html": "text/html; charset=utf-8",
  ".jpg": "image/jpeg",
  ".png": "image/png",
  ".json": "application/json",
};

const PAGE = `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Bathysphere renderer test</title>
<link rel="stylesheet" href="/page.css">
<script type="module" src="/harness.js"></script>
</head>
<body><div id="app"></div></body>
</html>`;

const PAGE_CSS = "html, body { margin: 0; height: 100%; background: #000; } #app { position: fixed; inset: 0; }";

export interface TestServer {
  url: string;
  close(): Promise<void>;
}

function mediaFile(ref: string): string {
  const name = ref.split(/[/?#]/).filter(Boolean).pop() ?? "";
  const base = name.replace(/\.[a-z0-9]+$/i, "");
  for (const candidate of [`${base}.jpg`, `${base}.png`]) {
    const p = join(PKG, "test/media/img", candidate);
    if (existsSync(p)) return p;
  }
  return join(PKG, "test/media/img/poster.jpg");
}

export async function startServer(opts: { csp?: string } = {}): Promise<TestServer> {
  const csp = opts.csp ?? webCsp();
  const server = createServer((req: IncomingMessage, res: ServerResponse) => {
    const url = new URL(req.url ?? "/", "http://127.0.0.1");
    const send = (status: number, type: string, body: string | Buffer, extra: Record<string, string> = {}): void => {
      res.writeHead(status, { "content-type": type, "x-content-type-options": "nosniff", "cross-origin-resource-policy": "same-origin", ...extra });
      res.end(body);
    };
    if (url.pathname === "/" || url.pathname === "/index.html") {
      send(200, TYPES[".html"]!, PAGE, { "content-security-policy": csp, "referrer-policy": "no-referrer", "x-frame-options": "DENY" });
      return;
    }
    if (url.pathname === "/page.css") return send(200, TYPES[".css"]!, PAGE_CSS);
    if (url.pathname === "/harness.js") return send(200, TYPES[".js"]!, readFileSync(join(PKG, ".test-out/harness.js")));
    if (url.pathname.startsWith("/dist/")) {
      const rel = normalize(url.pathname.slice("/dist/".length));
      if (rel.startsWith("..")) return send(404, "text/plain", "no");
      const p = join(PKG, "dist", rel);
      if (!existsSync(p)) return send(404, "text/plain", "no");
      return send(200, TYPES[extname(p)] ?? "application/octet-stream", readFileSync(p));
    }
    if (url.pathname.startsWith("/media/")) {
      const ref = url.searchParams.get("u") ?? "";
      if (ref.includes("missing")) return send(404, "text/plain", "not in a delivered tree");
      const p = mediaFile(ref);
      return send(200, TYPES[extname(p)]!, readFileSync(p), { "content-security-policy": "sandbox; default-src 'none'" });
    }
    send(404, "text/plain", "not found");
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address() as AddressInfo;
  return {
    url: `http://127.0.0.1:${port}`,
    close: () => new Promise<void>((resolve) => server.close(() => resolve())),
  };
}
