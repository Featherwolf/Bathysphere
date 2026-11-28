// SPDX-License-Identifier: MIT
/**
 * The generated files of a converted plugin: src/main.tsx (Bathysphere's definePlugin), the backend
 * stubs, the icon and missing-name stand-ins, package.json, tsconfig.json, a smoke test and a README.
 */
import type { BackendUse, Collector, StubbedDep } from "./collect.js";
import type { ManifestPlan } from "./manifest.js";
import type { PyMethod, PythonReport } from "./python.js";

/** Feature module → the permission it needs (src/runtime/features). */
export const FEATURE_PERMISSIONS: Readonly<Record<string, string>> = {
  toasts: "notifications",
  net: "network",
  storage: "storage",
  openurl: "ui.openUrl",
  clipboard: "clipboard.write",
  "steam-apps": "steam.apps.read",
  "steam-launch": "steam.apps.launch",
  "steam-call": "steam.shim",
};

export interface MainOptions {
  license: string;
  name: string;
  entryImport: string | undefined;
  panels: ManifestPlan["panels"];
  features: string[];
  qam: boolean;
}

function comment(s: string, width = 100): string[] {
  const out: string[] = [];
  let line = "//";
  for (const w of s.split(/\s+/)) {
    if (line.length + 1 + w.length > width) {
      out.push(line);
      line = "//";
    }
    line += ` ${w}`;
  }
  if (line !== "//") out.push(line);
  return out;
}

export function mainTsx(o: MainOptions): string {
  const lines = [
    `// SPDX-License-Identifier: ${o.license}`,
    ...comment(`${o.name}, converted from its Decky plugin by bathys-codemod. BATHYSPHERE-PORT.md lists every construct the codemod found, what it became, and what is left to do.`),
    "//",
    ...comment("The Decky plugin's own code is in src/ported/: its React components run on the compatibility runtime in src/decky/ (lazy elements, hooks and stand-ins for @decky/ui, @decky/api, SteamClient and the DOM). This file is the Bathysphere side (SPEC §5.2): definePlugin with a panel for Decky's Quick Access content and one for each Decky route."),
    `import { definePlugin } from "@bathysphere/sdk";`,
    `import { decky } from "./decky/compat";`,
  ];
  for (const f of o.features) lines.push(`import "./decky/features/${f}"; // permission ${FEATURE_PERMISSIONS[f] ?? "?"}`);
  if (o.entryImport) lines.push(`import deckyPlugin from ${JSON.stringify(o.entryImport)};`);
  lines.push("", `const TITLE = ${JSON.stringify(o.name)};`, "", "export default definePlugin({");
  lines.push("  // Runs the Decky definePlugin() callback once: its routes, listeners and patches register here.");
  lines.push(`  activate: (ctx) => decky.activate(ctx, ${o.entryImport ? "deckyPlugin" : "undefined"}),`);
  lines.push("  // Decky's onDismount.");
  lines.push("  deactivate: () => decky.deactivate(),");
  lines.push("  panels: {");
  for (const p of o.panels) {
    if (!p.route) {
      lines.push("    // Decky's Quick Access panel (definePlugin `content`), on the plugin's page in Bathysphere Home.");
      lines.push(`    ${p.id}: (ctx) => decky.renderContent(ctx, { title: decky.title(TITLE) }),`);
    } else {
      lines.push(`    // routerHook.addRoute(${JSON.stringify(p.route)})${p.site ? ` (${p.site.file}:${p.site.line})` : ""}: a full page in Decky, a panel here.`);
      lines.push(`    ${JSON.stringify(p.id)}: (ctx) => decky.renderRoute(ctx, ${JSON.stringify(p.route)}, { title: ${JSON.stringify(p.title)} }),`);
    }
  }
  lines.push("  },");
  if (o.qam) {
    lines.push("  // The same content in Steam's Quick Access menu (an L3 point: it may pause after Steam updates).");
    lines.push("  quickAccessTabs: {");
    lines.push("    qam: (ctx) => decky.renderContent(ctx, { title: decky.title(TITLE) }),");
    lines.push("  },");
  }
  lines.push("});", "");
  return lines.join("\n");
}

function docComment(lines: string[], indent = "  "): string {
  return [`${indent}/**`, ...lines.map((l) => `${indent} * ${l}`.trimEnd()), `${indent} */`].join("\n");
}

function tsIdent(name: string): string {
  return /^[A-Za-z_$][\w$]*$/.test(name) ? name : JSON.stringify(name);
}

const DESTINATION_TEXT: Readonly<Record<PyMethod["destination"], string>> = {
  plugin: "the plugin (TypeScript)",
  storage: "host.storage",
  broker: "broker methods (host.*)",
  provider: "the system.* broker methods or a Hw1 provider (SPEC §11)",
  instructions: "contributes.instructions (the user runs it) or a provider",
  remove: "nothing (remove it)",
};

export function backendTs(license: string, collector: Collector, python: PythonReport): string {
  const methods = new Map(python.methods.map((m) => [m.name, m]));
  const uses = [...collector.backend.values()].sort((a, b) => (a.legacy === b.legacy ? (a.name < b.name ? -1 : 1) : a.legacy ? 1 : -1));
  const modern = uses.filter((u) => !u.legacy);
  const legacy = uses.filter((u) => u.legacy);
  const needsHost = modern.some((u) => methods.get(u.name)?.storage);
  const lines: string[] = [
    `// SPDX-License-Identifier: ${license}`,
    ...comment("The Decky plugin's Python backend (main.py), as stubs. Bathysphere does not run Python backends: plugin code runs only in the host's sandbox (SPEC §5), and nothing in Bathysphere runs as root (SPEC §1)."),
    ...comment("Each stub rejects with HostError ENOTSUP, like a broker method that is not available, so the converted UI shows its error paths. Port each method: to the plugin itself (TypeScript here, with host.* broker methods), to contributes.instructions for commands the user runs as an administrator (SPEC §3.2), or, for privileged hardware work, to a Hw1 provider (SPEC §11), a system package that runs as its own non-root user. BATHYSPHERE-PORT.md says which, per method."),
    ...(needsHost ? [`import { host, type Json } from "@bathysphere/sdk";`] : []),
    ...(() => {
      const names = [modern.some((u) => !methods.get(u.name)?.storage) ? "backendMethod" : "", legacy.length ? "backendLegacyMethod" : ""].filter(Boolean);
      return names.length ? [`import { ${names.join(", ")} } from "./compat";`] : [];
    })(),
    "",
    "export const backend = {",
  ];
  for (const u of modern) lines.push(...backendEntry(u, methods.get(u.name)));
  lines.push("};", "");
  lines.push("/** decky-frontend-lib v3 `serverAPI.callPluginMethod` stubs: they resolve `{success: false, result}`. */");
  lines.push("export const backendLegacy = {");
  for (const u of legacy) lines.push(...backendEntry(u, methods.get(u.name)));
  lines.push("};", "");
  return lines.join("\n");
}

function backendEntry(u: BackendUse, m: PyMethod | undefined): string[] {
  const doc: string[] = [];
  if (m) {
    doc.push(`Python: \`${m.async ? "async " : ""}def ${m.name}(self${m.params.length ? `, ${m.params.join(", ")}` : ""})\` (main.py:${m.line}).`);
    doc.push(`Does: ${m.tags.length ? m.tags.join(", ") : "computation only"}${m.commands.length ? ` (runs ${m.commands.join(", ")})` : ""}.`);
    doc.push(`Goes to: ${DESTINATION_TEXT[m.destination]}. ${m.suggestion}`);
  } else {
    doc.push("Python: not found in main.py's class Plugin (a helper module, or a name built at run time?).");
  }
  if (u.argsType || u.resultType) doc.push(`Decky signature: \`${u.legacy ? "callPluginMethod" : "callable"}<${u.argsType ?? "unknown[]"}, ${u.resultType ?? "unknown"}>\`.`);
  doc.push(`Called from ${u.sites.slice(0, 4).map((s) => `${s.file}:${s.line}`).join(", ")}${u.sites.length > 4 ? ` and ${u.sites.length - 4} more` : ""}.`);
  const key = tsIdent(u.name);
  if (u.legacy) return [docComment(doc), `  ${key}: backendLegacyMethod(${JSON.stringify(u.name)}),`];
  const st = m?.storage;
  if (st) {
    doc.push("Generated from the Python body (one setting read or write): check it.");
    const params = (m?.params ?? []).map((p, i) => `${/^[A-Za-z_$][\w$]*$/.test(p) && p !== "default" ? p : `arg${i}`}?: unknown`);
    const pname = (p: string | undefined): string => {
      const i = p === undefined ? -1 : (m?.params ?? []).indexOf(p);
      return i < 0 ? "undefined" : /^[A-Za-z_$][\w$]*$/.test(p!) && p !== "default" ? p! : `arg${i}`;
    };
    const keyExpr = st.key !== undefined ? JSON.stringify(st.key) : `String(${pname(st.keyParam)})`;
    if (st.kind === "get") {
      return [docComment(doc), `  ${key}: async (${params.join(", ")}): Promise<unknown> => (await host.storage.get(${keyExpr})) ?? ${st.defaultParam ? pname(st.defaultParam) : "null"},`];
    }
    return [docComment(doc), `  ${key}: async (${params.join(", ")}): Promise<boolean> => {`, `    await host.storage.set(${keyExpr}, (${pname(st.valueParam)} ?? null) as Json);`, "    return true;", "  },"];
  }
  return [docComment(doc), `  ${key}: backendMethod(${JSON.stringify(u.name)}),`];
}

export function iconsTs(license: string, icons: ReadonlyMap<string, string | undefined>): string {
  const lines = [
    `// SPDX-License-Identifier: ${license}`,
    ...comment("react-icons stand-ins. Bathysphere icons are names from a fixed set (SPEC §6.7), drawn by the host; an icon element on its own draws nothing. As an `icon` prop each one below becomes the name after it, when one is close enough."),
    `import { icon } from "./compat";`,
    "",
  ];
  for (const [name, mapped] of [...icons].sort((a, b) => (a[0] < b[0] ? -1 : 1))) {
    lines.push(`export const ${name} = icon(${JSON.stringify(name)}${mapped ? `, ${JSON.stringify(mapped)}` : ""});${mapped ? "" : " // no SPEC §6.7 icon is close"}`);
  }
  lines.push("");
  return lines.join("\n");
}

export function missingTs(license: string, missing: ReadonlyMap<string, ReadonlySet<string>>): string {
  const lines = [
    `// SPDX-License-Identifier: ${license}`,
    ...comment("Names the Decky plugin imports that have no stand-in in the compatibility runtime. Each is a stub that logs once and does nothing; BATHYSPHERE-PORT.md lists them under TODO."),
    `import { unsupported } from "./compat";`,
    "",
  ];
  for (const [module, names] of [...missing].sort((a, b) => (a[0] < b[0] ? -1 : 1))) {
    for (const n of [...names].sort()) {
      lines.push(`export const ${module.replace(/^@/, "").replace(/[^A-Za-z0-9_]/g, "_")}__${n} = unsupported(${JSON.stringify(`${n} (${module})`)});`);
    }
  }
  lines.push("");
  return lines.join("\n");
}

export function stubDepTs(license: string, pkg: string, dep: StubbedDep): string {
  const lines = [
    `// SPDX-License-Identifier: ${license}`,
    ...comment(`A stand-in for the npm package "${pkg}", which was not installed when the plugin was converted. Run \`npm install ${pkg}\`, point the imports back at "${pkg}" and delete this file.`),
    `import { unsupported } from "../compat";`,
    "",
    `const pkg = unsupported(${JSON.stringify(`${pkg} (not installed)`)});`,
    "export default pkg;",
  ];
  for (const n of [...dep.names].sort()) if (n !== "default") lines.push(`export const ${n} = unsupported(${JSON.stringify(`${pkg}.${n} (not installed)`)});`);
  lines.push("");
  return lines.join("\n");
}

export interface PackageJsonOptions {
  name: string;
  version: string;
  description: string;
  author: string;
  license: string;
  deps: ReadonlyMap<string, string>;
  sdkVersion: string;
  /** How package.json names the Bathysphere packages (default: `^<sdkVersion>` ranges). */
  bathysphere?: { sdk: string; fakeHost: string; pluginCli: string };
}

export function packageJson(o: PackageJsonOptions): string {
  const bs = o.bathysphere ?? { sdk: `^${o.sdkVersion}`, fakeHost: `^${o.sdkVersion}`, pluginCli: `^${o.sdkVersion}` };
  const deps: Record<string, string> = { "@bathysphere/sdk": bs.sdk };
  for (const [k, v] of [...o.deps].sort((a, b) => (a[0] < b[0] ? -1 : 1))) deps[k] = v;
  return `${JSON.stringify(
    {
      name: o.name,
      version: o.version,
      private: true,
      description: o.description,
      author: o.author,
      license: o.license,
      type: "module",
      scripts: {
        dev: "bathys-plugin dev",
        test: "bathys-plugin test",
        validate: "bathys-plugin validate",
        build: "bathys-plugin build",
        package: "bathys-plugin pack",
        typecheck: "tsc -p tsconfig.json",
      },
      dependencies: deps,
      devDependencies: {
        "@bathysphere/fake-host": bs.fakeHost,
        "@bathysphere/plugin-cli": bs.pluginCli,
        "@types/node": "^22.20.7",
        typescript: "^5.9.3",
      },
    },
    null,
    2,
  )}\n`;
}

export const TSCONFIG = `${JSON.stringify(
  {
    $comment:
      "Type checking for the plugin, which runs in Bathysphere's sandbox: ES2023 plus the runtime's own globals. The files in src/ported/ carry @ts-nocheck until they are ported (they keep their Decky types). bathys-plugin builds with esbuild; tsc only checks (npm run typecheck).",
    compilerOptions: {
      target: "ES2023",
      module: "ESNext",
      moduleResolution: "Bundler",
      lib: ["ES2023"],
      types: ["@bathysphere/sdk/runtime-globals"],
      strict: true,
      noImplicitReturns: true,
      isolatedModules: true,
      skipLibCheck: true,
      noEmit: true,
      allowJs: true,
      resolveJsonModule: true,
      jsx: "react-jsx",
      jsxImportSource: "@bathysphere/sdk",
    },
    include: ["src"],
  },
  null,
  2,
)}\n`;

export const TEST_TSCONFIG = `${JSON.stringify(
  {
    compilerOptions: { target: "ES2023", module: "ESNext", moduleResolution: "Bundler", lib: ["ES2023"], types: ["node"], strict: true, skipLibCheck: true, noEmit: true },
    include: ["."],
  },
  null,
  2,
)}\n`;

export function smokeTest(license: string, panels: ManifestPlan["panels"], qam: boolean): string {
  return `// SPDX-License-Identifier: ${license}
// Smoke test of the converted plugin (bathys-plugin test): every panel renders a valid tree in
// @bathysphere/fake-host, without the host's error card. Add tests for what you port.
import assert from "node:assert/strict";
import { test } from "node:test";
import { FakeHost, type FakeHostOptions } from "@bathysphere/fake-host";

const pluginDir = process.env.BATHYS_PLUGIN_DIR ?? "dist";
const mode = (process.env.BATHYS_FAKE_HOST_MODE ?? "auto") as NonNullable<FakeHostOptions["mode"]>;

const surfaces: Array<["panel" | "quickAccessTab", string]> = [
${[...panels.map((p) => `  ["panel", ${JSON.stringify(p.id)}],`), ...(qam ? [`  ["quickAccessTab", "qam"],`] : [])].join("\n")}
];

for (const [surface, id] of surfaces) {
  test(\`\${surface} \${id} renders\`, async () => {
    const host = await FakeHost.start({ pluginDir, mode });
    try {
      const s = await host.render(surface, id);
      assert.equal(s.errorCard, undefined, JSON.stringify(s.errorCard));
      assert.equal(s.tree.type, "panel");
      await host.settle();
    } finally {
      await host.stop();
    }
  });
}
`;
}

export function readme(o: { name: string; license: string; deckyName: string; panels: ManifestPlan["panels"]; todos: number; deps: string[] }): string {
  return `<!-- SPDX-License-Identifier: ${o.license} -->
# ${o.name} (Bathysphere port)

This project was converted from the Decky Loader plugin **${o.deckyName}** by \`bathys-codemod\`
(@bathysphere/codemod). It builds as a Bathysphere plugin (host API 1.1), but it is a skeleton: read
**BATHYSPHERE-PORT.md** first. It lists every construct the codemod found, what each became, how sure
the codemod is, and ${o.todos} things to do by hand.

\`\`\`sh
npm install${o.deps.length ? `            # also installs ${o.deps.join(", ")}` : ""}
npx bathys-plugin dev  # preview at http://127.0.0.1:5175/ (1280x800, gamepad and keyboard)
npx bathys-plugin test # the smoke test in test/
npx bathys-plugin validate
npx bathys-plugin pack
\`\`\`

## Layout

| Path | What it is |
|---|---|
| \`manifest.json\` | the Bathysphere manifest (SPEC §3.2), inferred from plugin.json and package.json |
| \`src/main.tsx\` | Bathysphere's \`definePlugin\`: ${o.panels.map((p) => `panel \`${p.id}\``).join(", ")} |
| \`src/ported/\` | the Decky plugin's frontend, converted (it keeps \`// @ts-nocheck\` until you port each file) |
| \`src/decky/\` | the compatibility runtime: a small React-like renderer, hooks, and stand-ins for @decky/ui, @decky/api, SteamClient and browser globals; \`backend.ts\` holds the Python backend as stubs |
| \`assets/\` | the Decky plugin's assets (PNG, JPEG, WebP, JSON, TXT) |
| \`BATHYSPHERE-PORT.md\`, \`bathysphere-port.json\` | the porting report (Markdown and JSON) |

Porting means: replace each Python backend stub with TypeScript (or a provider, or instructions),
turn the converted React components into plain Bathysphere render functions over module state, and
remove \`src/decky/\` piece by piece. The SDK's README (\`@bathysphere/sdk\`) has the API.
`;
}
