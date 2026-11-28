// SPDX-License-Identifier: MIT
// Generates the SDK-side shared fixtures from the built SDK (dist/, via the package's exports):
//
//   schemas/fixtures/ui-trees/sdk-generated/<name>.json   trees the sample plugin renders
//   schemas/fixtures/broker/sdk-calls.json                every broker call host.* makes
//   schemas/fixtures/sdk-constants.json                   the SDK's name tables and UI limits
//   schemas/fixtures/sdk-sample-manifest.json             the sample plugin's manifest
//   schemas/fixtures/sdk-layers.json                      declaredLayers/robustness of the manifest fixtures
//
// The sample plugin (scripts/fixtures/sdk-sample.tsx) is bundled with esbuild (JSX automatic
// runtime, as plugin builds do) and run against a fake `globalThis.__bathys` bridge that carries the
// sample's manifest. Replies and broker params go through JSON, as on the wire. Broker results come
// from schemas/fixtures/broker/results.json (the host's shapes), so this also checks that every
// host.* wrapper accepts what the host returns; methods that file does not have yet fall back to
// scripts/fixtures/results-fallback.json (and the generator says which).
//
// bathys-proto validates the output (crates/bathys-proto/tests/sdk_interop.rs).
//
// Usage: node scripts/gen-fixtures.mjs           write the fixtures
//        node scripts/gen-fixtures.mjs --check   exit 1 if the committed fixtures are stale
import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";
import { build } from "esbuild";
import { declaredLayers, robustness } from "../dist/index.js";

const sdkRoot = join(dirname(fileURLToPath(import.meta.url)), "..");
const repo = join(sdkRoot, "..", "..");
const treesDir = join(repo, "schemas", "fixtures", "ui-trees", "sdk-generated");
const brokerDir = join(repo, "schemas", "fixtures", "broker");
const check = process.argv.includes("--check");

const wire = (v) => JSON.parse(JSON.stringify(v));
const pretty = (v) => `${JSON.stringify(v, null, 2)}\n`;

/** Bundles the sample plugin (with the SDK from dist/) into one ES module and imports it. */
async function loadSample() {
  const out = await build({
    entryPoints: [join(sdkRoot, "scripts", "fixtures", "sdk-sample.tsx")],
    absWorkingDir: sdkRoot,
    bundle: true,
    write: false,
    format: "esm",
    platform: "neutral",
    mainFields: ["module", "main"],
    target: "es2022",
    jsx: "automatic",
    jsxImportSource: "@bathysphere/sdk",
    logLevel: "warning",
  });
  const code = out.outputFiles[0].text;
  return import(`data:text/javascript;base64,${Buffer.from(code).toString("base64")}`);
}

/** A fake runtime bridge (SPEC §5.2) that records broker calls and pushed trees. */
function installBridge(results, manifest) {
  const bridge = {
    calls: [],
    pushes: [],
    logs: [],
    handler: undefined,
    version: 1,
    manifest,
    layers: { l0: true, l1: true, l2: true, l3: false },
    locale: "en",
    steamLanguage: "english",
    async call(m, p) {
      bridge.calls.push({ m, p: p === undefined ? {} : wire(p) });
      if (!Object.prototype.hasOwnProperty.call(results, m)) {
        throw Object.assign(new Error(`no sample result for ${m} in results.json`), { code: "EINTERNAL" });
      }
      return wire(results[m]);
    },
    onInvoke(h) {
      bridge.handler = h;
    },
    pushTree(surface, id, tree, inst) {
      bridge.pushes.push({ surface, id, inst, tree: wire(tree) });
    },
    log(level, ...args) {
      bridge.logs.push([level, ...args.map(String)].join(" "));
    },
  };
  globalThis.__bathys = bridge;
  return bridge;
}

async function invoke(bridge, m, p) {
  return wire(await bridge.handler(m, p));
}

function findByKey(node, key) {
  if (node && typeof node === "object") {
    if (node.key === key) return node;
    for (const c of node.children ?? []) {
      const f = findByKey(c, key);
      if (f) return f;
    }
  }
  return undefined;
}

/** Shared host results, plus the SDK's fallbacks for methods the shared file does not have yet. */
function loadResults() {
  const shared = JSON.parse(readFileSync(join(brokerDir, "results.json"), "utf8")).results;
  const fallback = JSON.parse(readFileSync(join(sdkRoot, "scripts", "fixtures", "results-fallback.json"), "utf8")).results;
  const used = Object.keys(fallback).filter((m) => !Object.prototype.hasOwnProperty.call(shared, m)).sort();
  return { results: { ...fallback, ...shared }, fallbackUsed: used };
}

async function generate() {
  const { results, fallbackUsed } = loadResults();
  const sample = await loadSample();
  const bridge = installBridge(results, wire(sample.MANIFEST));
  sample.register();
  await invoke(bridge, "activate", { settings: { showPlaytime: true, fontSize: 14 } });

  const files = new Map();
  for (const [name, surface, id, inst, ctx] of sample.RENDERS) {
    files.set(join(treesDir, `${name}.json`), await invoke(bridge, "render", { surface, id, inst, ctx }));
  }
  // A UI event re-renders the open surfaces (autoRefresh) with fresh handler ids.
  const qamRender = sample.RENDERS.find((r) => r[0] === "quick-access-tab");
  const qam = files.get(join(treesDir, "quick-access-tab.json"));
  const tabs = findByKey(qam, "tabs");
  if (!tabs) throw new Error("quick-access-tab: no node with key \"tabs\"");
  bridge.pushes.length = 0;
  await invoke(bridge, "ui.event", { surface: "quickAccessTab", id: "performance", inst: qamRender[3], handler: tabs.onChange, value: "gpu" });
  const pushed = bridge.pushes.find((p) => p.surface === "quickAccessTab" && p.id === "performance" && p.inst === qamRender[3]);
  if (!pushed) throw new Error("ui.event did not push the quick access tab");
  files.set(join(treesDir, "quick-access-tab-after-tab-change.json"), pushed.tree);

  bridge.calls.length = 0;
  const phaseA = sample.RENDERS.find((r) => r[0] === "phase-a");
  await sample.exerciseHost({ surface: phaseA[1], id: phaseA[2], inst: phaseA[3] });
  const modalCall = bridge.calls.find((c) => c.m === "ui.modal.open");
  if (!modalCall) throw new Error("exerciseHost did not open a modal");
  files.set(join(treesDir, "modal.json"), modalCall.p.tree);
  // Lazy subscriptions from host.events.on would land here too; keep the order of the calls.
  files.set(
    join(brokerDir, "sdk-calls.json"),
    {
      $comment:
        "SPDX-License-Identifier: MIT. Generated by packages/sdk/scripts/gen-fixtures.mjs: every broker call (method m, params p as sent on the wire) that the SDK's host.* wrappers make in scripts/fixtures/sdk-sample.tsx. crates/bathys-proto/tests/sdk_interop.rs checks each against bathys_proto::rpc::broker::normalize_params. Do not edit by hand.",
      calls: bridge.calls,
    },
  );
  // The SDK's declared layers and robustness label of every valid shared manifest fixture (and the
  // sample's), which bathys-proto compares with Manifest::declared_layers and layers::robustness.
  const manifestsDir = join(repo, "schemas", "fixtures", "manifests", "valid");
  const layers = {};
  for (const f of readdirSync(manifestsDir).filter((x) => x.endsWith(".json")).sort()) {
    const m = JSON.parse(readFileSync(join(manifestsDir, f), "utf8"));
    layers[f] = { layers: declaredLayers(m), robustness: robustness(m) };
  }
  layers["(sdk-sample-manifest.json)"] = { layers: declaredLayers(sample.MANIFEST), robustness: robustness(sample.MANIFEST) };
  files.set(join(repo, "schemas", "fixtures", "sdk-layers.json"), {
    $comment:
      "SPDX-License-Identifier: MIT. Generated by packages/sdk/scripts/gen-fixtures.mjs: declaredLayers() and robustness() of the SDK for each schemas/fixtures/manifests/valid/*.json file and the sample manifest. crates/bathys-proto/tests/sdk_interop.rs compares them with the host's. Do not edit by hand.",
    manifests: layers,
  });
  // The sample's manifest, so bathys-proto can check it with Manifest::parse and validate the
  // generated trees with its tree context (instructions and setting references).
  files.set(join(repo, "schemas", "fixtures", "sdk-sample-manifest.json"), wire(sample.MANIFEST));
  files.set(join(repo, "schemas", "fixtures", "sdk-constants.json"), {
    $comment:
      "SPDX-License-Identifier: MIT. Generated by packages/sdk/scripts/gen-fixtures.mjs from the built SDK: its name tables and UI limits. crates/bathys-proto/tests/sdk_interop.rs checks each against bathys-proto. Do not edit by hand.",
    hostApiVersion: sample.sdk.HOST_API_VERSION,
    errorCodes: sample.sdk.ERROR_CODES,
    events: sample.sdk.EVENT_NAMES,
    surfaces: sample.sdk.SURFACE_KINDS,
    permissions: sample.sdk.PERMISSIONS,
    nodeTypes: sample.sdk.NODE_TYPES,
    limits: sample.sdk.LIMITS,
  });
  const warnings = bridge.logs.filter((l) => l.startsWith("warn") || l.startsWith("error"));
  if (warnings.length) throw new Error(`the sample plugin logged:\n${warnings.join("\n")}`);
  return { files, fallbackUsed };
}

const { files, fallbackUsed } = await generate();
if (fallbackUsed.length) {
  console.log(`note: schemas/fixtures/broker/results.json has no sample result for ${fallbackUsed.join(", ")}; used scripts/fixtures/results-fallback.json`);
}
const expected = new Map([...files].map(([p, v]) => [p, pretty(v)]));
const stale = [...expected].filter(([p, text]) => !existsSync(p) || readFileSync(p, "utf8") !== text).map(([p]) => p);
const extra = existsSync(treesDir)
  ? readdirSync(treesDir).map((f) => join(treesDir, f)).filter((p) => p.endsWith(".json") && !expected.has(p))
  : [];

if (check) {
  if (stale.length || extra.length) {
    for (const p of stale) console.error(`stale: ${relative(repo, p)}`);
    for (const p of extra) console.error(`not generated: ${relative(repo, p)}`);
    console.error("run `node packages/sdk/scripts/gen-fixtures.mjs` and commit the result");
    process.exit(1);
  }
  console.log(`${expected.size} SDK fixtures are up to date`);
} else {
  mkdirSync(treesDir, { recursive: true });
  for (const p of extra) rmSync(p);
  for (const [p, text] of expected) writeFileSync(p, text);
  console.log(`wrote ${expected.size} fixtures (${stale.length} changed, ${extra.length} removed)`);
}
