// SPDX-License-Identifier: MIT
/**
 * The porting report: BATHYSPHERE-PORT.md (for people) and bathysphere-port.json (for tools). It
 * lists every construct the conversion met with what it became and how sure the codemod is, the
 * manifest's fields and where they came from, the Python backend method by method, and a TODO list.
 * Its content depends only on the input (no dates, no absolute paths), so it can be snapshotted.
 */
import { declaredLayers, hostnameProblem, robustness } from "@bathysphere/sdk";
import { CATEGORY_ORDER, CATEGORY_TITLES, type Collector, type Construct, type Site } from "./collect.js";
import type { ManifestPlan } from "./manifest.js";
import type { Confidence } from "./mappings.js";
import type { DeckyProject } from "./project.js";
import type { PythonReport } from "./python.js";

export const REPORT_SCHEMA = "bathysphere.codemod-report/1";

export interface CheckResult {
  step: "validate" | "build" | "render";
  ok: boolean;
  detail: string;
}

export interface ReportInput {
  project: DeckyProject;
  collector: Collector;
  python: PythonReport;
  plan: ManifestPlan;
  /** How the input is named in the report (a relative path or the directory name). */
  inputName: string;
  version: string;
  converted: Array<{ from: string; to: string }>;
  unreached: string[];
  generated: string[];
  check?: CheckResult[];
}

export interface Todo {
  text: string;
  sites: Site[];
  priority: number;
}

export interface Group {
  category: Construct["category"];
  name: string;
  mapping: string;
  confidence: Confidence;
  count: number;
  sites: Site[];
  dropped: Record<string, { reason: string; count: number }>;
  contribution?: string;
}

const CONF_ORDER: Readonly<Record<Confidence, number>> = { high: 0, medium: 1, low: 2, none: 3 };
const LABELS: Readonly<Record<string, string>> = { outsideSteam: "Runs outside Steam", stableApi: "Uses Steam's stable API", mayPause: "May pause after Steam updates" };

function cmp(a: string, b: string): number {
  return a < b ? -1 : a > b ? 1 : 0;
}

function siteKey(s: Site): string {
  return `${s.file}:${String(s.line).padStart(6, "0")}`;
}

export function groupConstructs(constructs: readonly Construct[]): Group[] {
  const groups = new Map<string, Group>();
  for (const c of constructs) {
    const base = c.name.replace(/ ×\d+$/, "");
    const mult = Number(/ ×(\d+)$/.exec(c.name)?.[1] ?? 1);
    const k = `${c.category}\u0000${base}\u0000${c.mapping}\u0000${c.confidence}\u0000${c.contribution ?? ""}`;
    let g = groups.get(k);
    if (!g) {
      g = { category: c.category, name: base, mapping: c.mapping, confidence: c.confidence, count: 0, sites: [], dropped: {}, ...(c.contribution ? { contribution: c.contribution } : {}) };
      groups.set(k, g);
    }
    g.count += mult;
    g.sites.push({ file: c.file, line: c.line });
    for (const [p, reason] of Object.entries(c.dropped ?? {})) {
      const d = (g.dropped[p] ??= { reason, count: 0 });
      d.count++;
    }
  }
  const out = [...groups.values()];
  for (const g of out) g.sites.sort((a, b) => cmp(siteKey(a), siteKey(b)));
  out.sort((a, b) => CATEGORY_ORDER.indexOf(a.category) - CATEGORY_ORDER.indexOf(b.category) || cmp(a.name.toLowerCase(), b.name.toLowerCase()) || CONF_ORDER[a.confidence] - CONF_ORDER[b.confidence] || cmp(a.mapping, b.mapping));
  return out;
}

export function todos(input: ReportInput): Todo[] {
  const map = new Map<string, Todo>();
  const add = (text: string, priority: number, site?: Site): void => {
    let t = map.get(text);
    if (!t) map.set(text, (t = { text, sites: [], priority }));
    t.priority = Math.min(t.priority, priority);
    if (site && !t.sites.some((s) => s.file === site.file && s.line === site.line)) t.sites.push(site);
  };
  const { collector, python, plan, project } = input;
  const pyMethods = new Map(python.methods.map((m) => [m.name, m]));
  for (const b of [...collector.backend.values()].sort((a, b) => cmp(a.name, b.name))) {
    const m = pyMethods.get(b.name);
    if (m?.storage) {
      add(`Check the generated host.storage version of the Python method ${b.name}() in src/decky/backend.ts`, 2, b.sites[0]);
      continue;
    }
    add(`Port the Python method ${b.name}()${m ? ` (main.py:${m.line})` : ""}: ${m ? m.suggestion : "not found in main.py; find what it did"}`, 1, b.sites[0]);
  }
  if (project.flags.includes("root") || project.flags.includes("_root")) {
    add("The Decky backend ran as root (plugin.json flags). Nothing in Bathysphere runs as root: move admin work to contributes.instructions and hardware control to the system.* broker methods or a Hw1 provider (SPEC §1, §3.2, §11)", 0);
  }
  for (const l of python.lifecycle) {
    if (l.name === "_main" && l.tags.some((t) => ["timers", "emits events", "network", "runs commands"].includes(t))) {
      add(`Python _main (main.py:${l.line}) did background work (${l.tags.join(", ")}): move it to the plugin's activate and timers (manifest contributes.background keeps a plugin running)`, 1);
    }
  }
  for (const c of collector.constructs) if (c.todo) add(c.todo, c.confidence === "none" ? 2 : 3, c);
  for (const n of plan.notes) if (n.todo) add(n.todo, n.field === "id" || n.field === "name" || n.field === "license" ? 1 : 4);
  if (!project.license) add("Add a LICENSE file: the catalog requires README.md and LICENSE (SPEC §3.1)", 4);
  for (const f of collector.failures) add(`The codemod could not convert part of ${f.file} (${f.error}); port it by hand`, 1, { file: f.file, line: 0 });
  add("Port the converted React components (src/ported/) to plain Bathysphere render functions over module state, then delete src/decky/ (see How the port works)", 5);
  add("Write tests for what you port (test/main.test.ts only checks that every panel renders)", 6);
  return [...map.values()].sort((a, b) => a.priority - b.priority || cmp(a.text, b.text));
}

function esc(s: string): string {
  return s.replace(/\|/g, "\\|").replace(/\r?\n/g, " ");
}

function code(s: string): string {
  const t = s.replace(/\r?\n/g, " ");
  return t.includes("`") ? `\`\` ${t} \`\`` : `\`${t}\``;
}

function where(sites: readonly Site[], max = 3): string {
  const uniq: Site[] = [];
  for (const s of sites) if (!uniq.some((u) => u.file === s.file && u.line === s.line)) uniq.push(s);
  const shown = uniq.slice(0, max).map((s) => (s.line > 0 ? `${s.file}:${s.line}` : s.file));
  return shown.join(", ") + (uniq.length > max ? ` (+${uniq.length - max})` : "");
}

export function robustnessOf(manifest: Record<string, unknown>): { label: string; layers: string[] } {
  try {
    const r = robustness(manifest as never);
    const l = declaredLayers(manifest as never) as unknown as Record<string, boolean>;
    const layers = Object.keys(l).filter((k) => l[k]).sort();
    return { label: LABELS[r] ?? String(r), layers };
  } catch {
    return { label: "unknown", layers: [] };
  }
}

export function renderMarkdown(input: ReportInput): string {
  const { project, collector, python, plan } = input;
  const groups = groupConstructs(collector.constructs);
  const todoList = todos(input);
  const counts: Record<Confidence, number> = { high: 0, medium: 0, low: 0, none: 0 };
  for (const g of groups) counts[g.confidence] += g.count;
  const rob = robustnessOf(plan.manifest);
  const name = String(plan.manifest.name);
  const out: string[] = [];
  const p = (...l: string[]): void => {
    out.push(...l);
  };
  const pyCalled = [...collector.backend.values()];
  const api = project.api === "decky-frontend-lib" ? "decky-frontend-lib (v3, `serverAPI`)" : project.api === "mixed" ? "@decky/api and decky-frontend-lib" : project.api === "@decky/api" ? "@decky/api + @decky/ui (v4)" : "unknown";

  p(`# Porting report: ${name}`, "");
  p(`Converted from the Decky Loader plugin in \`${input.inputName}\` by bathys-codemod ${input.version}, for Bathysphere host API 1.1.0 (SPEC v1.1). The converted project builds; it is a skeleton to port from, not a finished port.`, "");
  p("## Summary", "");
  p("| | |", "|---|---|");
  p(`| Decky API | ${api} |`);
  p(`| Frontend files converted | ${input.converted.filter((c) => /\.(tsx?|jsx?|mjs|cjs)$/.test(c.from)).length}${input.unreached.length ? ` (${input.unreached.length} more under the source directory are not imported from the entry)` : ""} |`);
  p(`| Constructs found | ${groups.reduce((n, g) => n + g.count, 0)}: ${counts.high} high, ${counts.medium} medium, ${counts.low} low, ${counts.none} none |`);
  p(`| Python backend | ${python.found ? `${python.methods.length} method${python.methods.length === 1 ? "" : "s"} in main.py's class Plugin, ${pyCalled.length} called from the frontend` : "no main.py"}${project.flags.length ? `; plugin.json flags: ${project.flags.map((f) => `\`${f}\``).join(", ")}` : ""} |`);
  p(`| Permissions | ${(plan.manifest.permissions as string[]).length ? (plan.manifest.permissions as string[]).map((x) => `\`${x}\``).join(", ") : "none"} |`);
  p(`| Panels | ${plan.panels.map((x) => `\`${x.id}\`${x.route ? ` (route ${x.route})` : ""}`).join(", ")} |`);
  p(`| Robustness label | "${rob.label}" (declared layers: ${rob.layers.join(", ") || "none"}) |`);
  p(`| TODO items | ${todoList.length} |`);
  if (input.check) {
    for (const c of input.check) p(`| ${c.step} | ${c.ok ? "ok" : "FAILED"}: ${esc(c.detail)} |`);
  }
  p("");
  p("Confidence: **high**: the same behaviour in Bathysphere; **medium**: works, with the differences noted; **low**: an approximation, review it; **none**: no equivalent, port it by hand.", "");

  p("## How the port works", "");
  p(
    "- `src/main.tsx` is the Bathysphere plugin (SPEC §5.2): `activate` runs the Decky `definePlugin()` callback once, the panel `main` draws Decky's Quick Access `content`, each Decky route becomes a panel of its own, `deactivate` calls `onDismount`.",
    "- `src/ported/` is the Decky frontend, converted in place: @decky/ui components that have a Bathysphere node were rewritten to it (`B.Section`, `B.Toggle`, …, with `B` the SDK), `toaster.toast` became `host.toasts.show`, `fetch` and `fetchNoCors` became `host.net.fetch`, `showModal(<ConfirmModal>)` became `host.ui.confirm`, Python calls became stubs. Each file keeps `// @ts-nocheck` until it is ported.",
    "- `src/decky/` is the compatibility runtime that keeps the rest running: a small React-like renderer (elements render top-down on every change; `useState`, `useEffect`, context and class components work per component position, and every state change re-renders the whole surface), stand-ins for the remaining @decky/ui components and @decky/api, and for `SteamClient`, `window`, `document` and `localStorage`. Trees it builds are checked with the host's own rules (the SDK's `validateWireTree`) and repaired where they break them, with a line in the plugin log.",
    "- Plugin code never runs inside Steam in Bathysphere (SPEC §0). What Decky did by patching Steam's pages becomes a contribution the host draws (a game-page section, a Quick Access tab, a library context-menu entry), and the Python backend becomes TypeScript in the sandbox, user-run instructions, or a hardware provider.",
    "",
  );

  p("## Manifest", "");
  p("| Field | Value | From | Confidence |", "|---|---|---|---|");
  for (const n of plan.notes) p(`| ${esc(n.field)} | ${esc(n.value)} | ${esc(n.source)} | ${n.confidence} |`);
  if (collector.refusedHosts.size) {
    p("", "Hosts found but not added to `network`:", "");
    for (const [h, why] of [...collector.refusedHosts].sort((a, b) => cmp(a[0], b[0]))) p(`- \`${h}\`: ${why}`);
  }
  const mentioned = [...collector.mentionedHosts.keys()].filter((h) => !collector.network.has(h) && !collector.refusedHosts.has(h)).sort();
  if (mentioned.length) p("", `Other https hosts named in the frontend (not fetched by it, so not in \`network\`): ${mentioned.slice(0, 20).map((h) => `\`${h}\``).join(", ")}${mentioned.length > 20 ? `, and ${mentioned.length - 20} more` : ""}.`);
  if (plan.skippedAssets.length) {
    p("", "Assets left out of the package:", "");
    for (const s of plan.skippedAssets) p(`- \`${s.path}\`: ${s.reason}`);
  }
  p("");

  p("## Python backend", "");
  if (!python.found) {
    p("The plugin has no main.py.", "");
  } else {
    p(
      "Python backends do not run in Bathysphere. Plugin code runs only in the host's sandbox (QuickJS in WASI, SPEC §5): no Python, no processes, no files outside the plugin's own, no root (SPEC §1). Each method the frontend called is a stub in `src/decky/backend.ts` that rejects with `ENOTSUP`. Port each one to:",
      "",
      "- **the plugin**: TypeScript in `src/`, using broker methods (`host.storage`, `host.net.fetch`, `host.steam.*`, `host.fs.*`, `host.system.*`, SPEC §5.3) with the permissions they need;",
      "- **contributes.instructions** (SPEC §3.2): commands the user runs themselves in Desktop Mode, shown as a \"Run this yourself\" card, with an Administrator banner for `sudo`, `systemctl` and the like; the host never runs them;",
      "- **a Hw1 provider** (SPEC §11): privileged hardware control (power limits, fan, charge behaviour, …) lives in a system package that runs as its own non-root user and that hostd talks to over D-Bus. Use the `system.*` broker methods from the plugin; a provider is never part of a plugin.",
      "",
    );
    if (project.flags.includes("root") || project.flags.includes("_root")) {
      p("The Decky backend ran **as root** (`flags` in plugin.json). Bathysphere never runs plugin code as root, so everything privileged needs one of the last two routes.", "");
    }
    const rows = python.methods.map((m) => {
      const use = collector.backend.get(m.name) ?? collector.backend.get(`legacy:${m.name}`);
      return { m, use };
    });
    if (rows.length) {
      p("| Method | Called from | Does | Port to | How |", "|---|---|---|---|---|");
      for (const { m, use } of rows) {
        p(`| \`${m.name}(${m.params.join(", ")})\` main.py:${m.line} | ${use ? where(use.sites, 2) : "not called"} | ${esc([...m.tags, ...(m.commands.length ? [`runs ${m.commands.join(", ")}`] : [])].join(", ") || "computation")} | ${m.storage ? "host.storage (generated)" : m.destination} | ${esc(m.suggestion)} |`);
      }
      p("");
    }
    const notInPy = [...collector.backend.values()].filter((b) => !python.methods.some((m) => m.name === b.name));
    if (notInPy.length) p(`Called from the frontend but not in main.py's class Plugin: ${notInPy.map((b) => `\`${b.name}\``).sort().join(", ")}.`, "");
    if (python.lifecycle.length) {
      p("Lifecycle:", "");
      for (const l of python.lifecycle) {
        const to = l.name === "_main" ? "the plugin's `activate` (5 s) and timers; `contributes.background: true` keeps it running" : l.name === "_unload" ? "`deactivate` (2 s)" : l.name === "_uninstall" ? "nothing: hostd deletes the plugin's data on uninstall" : "nothing: Decky's settings and logs migration has no equivalent (data starts empty)";
        p(`- \`${l.name}\` (main.py:${l.line}${l.tags.length ? `; ${l.tags.join(", ")}` : ""}) → ${to}`);
      }
      p("");
    }
    if (python.emits.length) p(`Backend events (\`decky.emit\`): ${python.emits.map((e) => `\`${e}\``).join(", ")}. They never arrive; the plugin must produce what they carried itself.`, "");
    if (project.pyModules.length) p(`\`py_modules/\` (${project.pyModules.map((m) => `\`${m}\``).join(", ")}) is not used: Python does not run.`, "");
    for (const [dir, files] of Object.entries(project.extraDirs)) {
      const why = dir === "bin" ? "binaries cannot be packaged (packages hold only the bundled main.js and assets) and plugins cannot run them" : dir === "defaults" ? "Decky copies these next to the backend; put data the plugin reads under assets/ (read with host.plugin.asset.read)" : "backend sources (not converted)";
      p(`\`${dir}/\` (${files.length} file${files.length === 1 ? "" : "s"}): ${why}.`);
    }
    if (Object.keys(project.extraDirs).length) p("");
    const pyHosts = [...new Set(python.urls.map((u) => /^https?:\/\/([^/:?#@\\]+)(?=[/:?#]|$)/.exec(u)?.[1]?.toLowerCase()).filter((h): h is string => !!h && !hostnameProblem(h)))].sort();
    if (pyHosts.length) p(`Hosts the backend contacted (add them to \`network\` when you port the code that needs them): ${pyHosts.slice(0, 24).map((h) => `\`${h}\``).join(", ")}${pyHosts.length > 24 ? `, and ${pyHosts.length - 24} more` : ""}.`, "");
  }

  p("## Constructs", "");
  for (const cat of CATEGORY_ORDER) {
    const gs = groups.filter((g) => g.category === cat);
    if (!gs.length) continue;
    p(`### ${CATEGORY_TITLES[cat]}`, "");
    if (cat === "l3") {
      p("Decky plugins reach into Steam's own code (webpack modules, React trees, the router, CSS classes). In Bathysphere that is L3-only: the host's shim-l3 owns the few quarantined points (game-page section, Quick Access tab, library context menu) and draws the plugin's own trees there, health-gated per Steam build (SPEC §7.3). The last column is the closest contribution, or \"not supported\".", "");
      p("| Construct | Count | Where | In Bathysphere | Closest contribution |", "|---|---|---|---|---|");
      for (const g of gs) p(`| ${code(g.name)} | ${g.count} | ${where(g.sites)} | ${esc(g.mapping)} | ${esc(g.contribution ?? "not supported")} |`);
    } else {
      p("| Construct | Count | Where | In Bathysphere | Confidence |", "|---|---|---|---|---|");
      for (const g of gs) {
        const dropped = Object.entries(g.dropped).sort((a, b) => cmp(a[0], b[0]));
        const extra = dropped.length ? ` Props left out: ${dropped.map(([n, d]) => `\`${n}\`${d.count > 1 ? ` ×${d.count}` : ""} (${d.reason})`).join(", ")}.` : "";
        p(`| ${code(g.name)} | ${g.count} | ${where(g.sites)} | ${esc(g.mapping + extra)} | ${g.confidence} |`);
      }
    }
    p("");
  }

  p("## TODO", "");
  todoList.forEach((t, i) => p(`${i + 1}. [ ] ${t.text}${t.sites.length ? ` (${where(t.sites, 2)})` : ""}`));
  p("");

  p("## Files", "");
  p(`Generated: ${input.generated.map((f) => `\`${f}\``).join(", ")}.`, "");
  if (input.converted.length) {
    p("Converted:", "");
    for (const c of input.converted) p(`- \`${c.from}\` → \`${c.to}\``);
    p("");
  }
  if (input.unreached.length) p(`Not imported from the entry, so not converted: ${input.unreached.map((f) => `\`${f}\``).join(", ")}.`, "");
  if (plan.assets.length) p(`Assets copied: ${plan.assets.map((a) => `\`${a.to}\``).join(", ")}.`, "");
  return `${out.join("\n").replace(/\n{3,}/g, "\n\n").trimEnd()}\n`;
}

export function renderJson(input: ReportInput): string {
  const { project, collector, python, plan } = input;
  const groups = groupConstructs(collector.constructs);
  const rob = robustnessOf(plan.manifest);
  const sortedConstructs = [...collector.constructs].sort((a, b) => CATEGORY_ORDER.indexOf(a.category) - CATEGORY_ORDER.indexOf(b.category) || cmp(siteKey(a), siteKey(b)) || cmp(a.name, b.name));
  const report = {
    schema: REPORT_SCHEMA,
    codemod: input.version,
    input: input.inputName,
    deckyApi: project.api,
    flags: project.flags,
    manifest: plan.manifest,
    manifestNotes: plan.notes,
    robustness: rob,
    panels: plan.panels,
    python: {
      found: python.found,
      methods: python.methods,
      lifecycle: python.lifecycle,
      emits: python.emits,
      pyModules: project.pyModules,
    },
    backendCalls: [...collector.backend.values()].sort((a, b) => cmp(a.name, b.name)),
    constructs: sortedConstructs,
    groups,
    todos: todos(input),
    network: { hosts: [...collector.network.keys()].sort(), refused: Object.fromEntries([...collector.refusedHosts].sort((a, b) => cmp(a[0], b[0]))), dynamic: collector.dynamicFetches },
    features: [...collector.features].sort(),
    files: { generated: input.generated, converted: input.converted, unreached: input.unreached, assets: plan.assets.map((a) => a.to), skippedAssets: plan.skippedAssets },
    failures: collector.failures,
    ...(input.check ? { check: input.check } : {}),
  };
  return `${JSON.stringify(report, null, 2)}\n`;
}
