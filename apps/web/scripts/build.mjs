// SPDX-License-Identifier: GPL-2.0-or-later
// Builds apps/web/dist, which hostd serves from $prefix/share/bathysphere/web (SPEC §2, §8.1):
//   dist/index.html          GET /
//   dist/app/main.js         the whole app in one ES module (renderer bundled in; CSP script-src 'self')
//   dist/app/app.css         the stylesheet (CSP style-src 'self'; the renderer adopts its own)
//   dist/app/icon.svg        favicon
//   dist/app/NOTICE.txt      licences of what the bundle contains
// Output goes to a temporary directory first and replaces dist/ with a rename.
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, statSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { createRequire } from "node:module";
import { build } from "esbuild";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const pkg = JSON.parse(readFileSync(join(root, "package.json"), "utf8"));
const require = createRequire(join(root, "package.json"));
const rendererDir = dirname(require.resolve("@bathysphere/renderer/package.json"));
const repo = join(root, "..", "..");

// The consent catalogue's lines by id (SPEC §4.1), which the page shows hostd's prompt lines with.
const consentLines = Object.fromEntries(
  JSON.parse(readFileSync(join(repo, "crates/bathys-proto/consent-lines.json"), "utf8")).lines.map((e) => [e.id, e.line]),
);

const tmp = mkdtempSync(join(root, ".dist-tmp-"));
try {
  mkdirSync(join(tmp, "app"));
  const result = await build({
    entryPoints: [join(root, "src/main.ts")],
    outfile: join(tmp, "app/main.js"),
    bundle: true,
    format: "esm",
    platform: "browser",
    target: ["es2022", "chrome110", "firefox115", "safari16"],
    minify: true,
    charset: "utf8",
    legalComments: "none",
    banner: {
      js: "// SPDX-License-Identifier: GPL-2.0-or-later\n// Bathysphere web UI. Contains @bathysphere/renderer (MIT) and code adapted from EnhancedGV (BSD-3-Clause); see /app/NOTICE.txt.",
    },
    define: { __BATHYS_WEB_VERSION__: JSON.stringify(pkg.version), __CONSENT_LINES__: JSON.stringify(consentLines) },
    metafile: true,
    logLevel: "warning",
  });
  await build({
    entryPoints: [join(root, "src/styles/app.css")],
    outfile: join(tmp, "app/app.css"),
    bundle: true,
    minify: true,
    legalComments: "none",
    banner: { css: "/* SPDX-License-Identifier: GPL-2.0-or-later */" },
    logLevel: "warning",
  });
  copyFileSync(join(root, "src/index.html"), join(tmp, "index.html"));
  copyFileSync(join(root, "src/icon.svg"), join(tmp, "app/icon.svg"));

  const read = (p) => readFileSync(p, "utf8").trimEnd();
  const notice = [
    "Bathysphere web UI",
    `Copyright (c) 2026 Featherwolf. Licensed under the GNU General Public License, version 2 or (at your option) any later version.`,
    "The licence text is LICENSES/GPL-2.0-or-later.txt in the Bathysphere source (https://github.com/Featherwolf/bathysphere).",
    "",
    "main.js bundles the following components.",
    "",
    "========================================================================================",
    read(join(rendererDir, "NOTICE")),
    "",
    "----------------------------------------------------------------------------------------",
    "@bathysphere/renderer LICENSE",
    "",
    read(join(rendererDir, "LICENSE")),
    "",
  ].join("\n");
  writeFileSync(join(tmp, "app/NOTICE.txt"), notice + "\n");

  chmodSync(tmp, 0o755);
  const dist = join(root, "dist");
  const old = join(root, ".dist-old");
  if (existsSync(old)) rmSync(old, { recursive: true, force: true });
  if (existsSync(dist)) renameSync(dist, old);
  renameSync(tmp, dist);
  if (existsSync(old)) rmSync(old, { recursive: true, force: true });

  const size = (p) => statSync(join(dist, p)).size;
  const kb = (n) => `${(n / 1024).toFixed(1)} KiB`;
  console.log(`dist/app/main.js ${kb(size("app/main.js"))}, dist/app/app.css ${kb(size("app/app.css"))} (${Object.keys(result.metafile.inputs).length} inputs)`);
  void repo;
} catch (e) {
  rmSync(tmp, { recursive: true, force: true });
  throw e;
}
