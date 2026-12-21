// SPDX-License-Identifier: MIT
// The shared broker fixtures through both sandboxes:
//
// * replay: every sample result of schemas/fixtures/broker/results.json, served by a responder,
//   reaches plugin code unchanged (through QuickJS in native mode, V8 in vm mode);
// * fakes: every call of schemas/fixtures/broker/sdk-calls.json answered by the in-memory fakes
//   under hostd's rules. Outcomes are identical in both modes, results have the shape of the
//   canonical samples, and the refusals are exactly the ones the SPEC requires for this sequence.
import assert from "node:assert/strict";
import { describe, test } from "node:test";
import { FakeHost, type Fixtures, type Mode } from "@bathysphere/fake-host";
import type { Manifest } from "@bathysphere/sdk";
import { MANIFEST } from "../../sdk/scripts/fixtures/sdk-sample.js";
import { fixturesDir, MODES, NATIVE_SKIP, PROBE, readJson, type Outcome } from "./helpers.js";

const results = readJson(fixturesDir, "broker", "results.json").results as Record<string, unknown>;
const sdkCalls = readJson(fixturesDir, "broker", "sdk-calls.json").calls as Array<{ m: string; p: unknown }>;

/** The sample manifest, plus the probe's panel and a look (sdk-sample has none). */
const manifest: Manifest = {
  ...MANIFEST,
  contributes: {
    ...MANIFEST.contributes,
    panels: [...(MANIFEST.contributes?.panels ?? []), { id: "main", title: "Probe" }],
    looks: [{ id: "warm", title: "Warm", lut: "assets/warm.cube" }],
  },
};

const cube = (n: number) => `TITLE "warm"\nLUT_3D_SIZE ${n}\n${Array.from({ length: n ** 3 }, () => "0.5 0.4 0.3").join("\n")}\n`;
const PNG = Uint8Array.from(Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==", "base64"));

/** A minimal PE file with a VS_FIXEDFILEINFO of 1.2.3.4 / 1.2.0.0. */
function pe(): Uint8Array {
  const b = new Uint8Array(512);
  const dv = new DataView(b.buffer);
  b[0] = 0x4d;
  b[1] = 0x5a;
  dv.setUint32(0x3c, 0x80, true);
  dv.setUint32(0x80, 0x00004550, true);
  const at = 0x100;
  dv.setUint32(at, 0xfeef04bd, true);
  dv.setUint32(at + 8, (1 << 16) | 2, true);
  dv.setUint32(at + 12, (3 << 16) | 4, true);
  dv.setUint32(at + 16, (1 << 16) | 2, true);
  dv.setUint32(at + 20, 0, true);
  return b;
}

const fixtures: Fixtures = {
  assets: { "i18n/de.json": '{"hello":"Hallo"}', "assets/icon.png": PNG, "assets/hero.png": PNG, "assets/boot.webm": new Uint8Array([0x1a, 0x45, 0xdf, 0xa3, 0x42]), "assets/warm.cube": cube(2) },
  files: { "a.txt": "hi", "big.log": "x".repeat(6000), "a.bin": new Uint8Array([0, 1, 2]), "sub/x.txt": "x", "art/grid.png": PNG },
  home: { ".cache/xess/driver-status": "[general]\nvsync=0\n" },
  systemFiles: { "/proc/cmdline": "quiet splash\n", "/usr/share/vulkan/icd.d/intel_icd.x86_64.json": '{"ICD":{}}' },
  net: {
    routes: [
      { url: "https://api.example.com/notes", method: "POST", response: { status: 200, headers: { "x-trace": "1" }, body: { ok: true } } },
      { url: /^https:\/\/api\.example\.com\//, response: { status: 204 } },
      { url: "https://cdn.example.com/big.bin", response: { body: new Uint8Array([1, 2, 3, 255]) } },
    ],
  },
  steam: {
    apps: [
      {
        appid: 570,
        name: "Dota 2",
        installed: true,
        installDir: "dota 2 beta",
        sizeOnDisk: 40_000_000_000,
        lastPlayed: 1_700_000_000,
        playtimeMinutes: 6000,
        buildId: 14_000_000,
        lastUpdated: 1_700_000_000,
        launchOptions: "XESS=0 %command% -dx11",
        files: {
          install: { "game/bin/win64/dota2.exe": pe(), "game/bin/win64/libxess.dll": "dll", "game/dota/gameinfo.gi": "GameInfo" },
          prefix: { "drive_c/game/log.txt": "line 1\nline 2\n", "drive_c/game/game.ini": "[x]", "drive_c/users/steamuser/secret.ini": "no", "user.reg": "no" },
        },
      },
      {
        appid: 440,
        name: "Team Fortress 2",
        installed: false,
        playtimeMinutes: 90,
        library: { tags: [597, 3964], reviewPct: 93, deck: 3, added: 1_600_000_000, cover: "https://shared.steamstatic.com/store_item_assets/steam/apps/440/library_600x900.jpg" },
      },
    ],
    tagNames: { 597: "Casual", 3964: "Pixel Graphics" },
    callable: {
      methods: {
        "Apps.GetResolutionOverrideForApp": { permission: "steam.apps.read" },
        "System.GetSystemInfo": { permission: "system.info" },
      },
      stores: { appStore: { m_mapApps: { permission: "steam.apps.read" } } },
    },
    contract: { "Apps.GetResolutionOverrideForApp": 1, "System.GetSystemInfo": 0 },
    calls: { "Apps.GetResolutionOverrideForApp": (appid: unknown) => ({ appid, resolution: "Default" }), "System.GetSystemInfo": { sOSName: "SteamOS", authToken: "x" } },
    stores: { appStore: { m_mapApps: { size: 2 } } },
  },
  env: { session: { VK_DRIVER_FILES: "/usr/share/vulkan/icd.d/radeon_icd.x86_64.json", SECRET: "x" }, steam: {} },
  units: { "xess-check.service": { load: "loaded", active: "inactive", file: "enabled" } },
  device: { battery: { percent: 80, charging: true, ac: true } },
  dialogs: { confirm: [true, false], hardware: [true, true, true] },
};

async function fakesRun(mode: Mode): Promise<Outcome[]> {
  const host = await FakeHost.start({ bundle: PROBE, manifest, mode, fixtures, clock: "manual" });
  try {
    const main = await host.render("panel", "main");
    // exerciseHost's parent surface is the sample's "phase-a" panel; here it is the probe's panel.
    const calls = sdkCalls.map((c) => {
      const p = c.p as Record<string, unknown>;
      return p.id === "phase-a" ? { m: c.m, p: { ...p, id: "main", inst: main.inst } } : c;
    });
    return (await host.invoke("test.calls", { calls })) as Outcome[];
  } finally {
    await host.stop();
  }
}

async function replayRun(mode: Mode): Promise<Outcome[]> {
  const host = await FakeHost.start({ bundle: PROBE, manifest, mode, rateLimits: false, fixtures: { responders: results } });
  try {
    const firstCall = new Map<string, unknown>();
    for (const c of sdkCalls) if (!firstCall.has(c.m)) firstCall.set(c.m, c.p);
    return (await host.invoke("test.calls", { calls: [...firstCall].map(([m, p]) => ({ m, p })) })) as Outcome[];
  } finally {
    await host.stop();
  }
}

const cache = new Map<string, Promise<Outcome[]>>();
const once = (key: string, f: () => Promise<Outcome[]>) => {
  if (!cache.has(key)) cache.set(key, f());
  return cache.get(key)!;
};

/** Fields a result may carry beyond what its canonical sample shows (optional in §5.3). */
const OPTIONAL: Record<string, string[]> = {
  "net.fetch": ["saved"],
  "steam.apps.list[]": ["sizeOnDisk", "lastPlayed", "playtimeMinutes"],
  "steam.apps.details": ["installDir", "sizeOnDisk", "buildId", "lastUpdated", "compatTool", "shortcut"],
  "system.hardware.get.knobs[]": ["lease", "lastReadBack", "reason"],
  "system.sensors.read": ["cpuTempC", "gpu", "throttle", "fanRpm", "battery", "packageW"],
  "system.tdp.get": ["effective", "capped"],
  "system.gpu.get": ["clockMhz", "min", "max"],
  "system.energy.get": ["degraded"],
  "system.fan.get": ["reverted"],
  "system.power.conflicts[]": ["unit"],
};

/** Shape problems of `v` against the canonical sample `s` (same JSON types; keys ⊆ sample ∪ optional; sample keys present). */
function shapeProblems(path: string, v: unknown, s: unknown, open: boolean): string[] {
  const type = (x: unknown) => (x === null ? "null" : Array.isArray(x) ? "array" : typeof x);
  if (s === null || v === null) return [];
  if (type(v) !== type(s)) return [`${path}: ${type(v)} where the sample has ${type(s)}`];
  if (Array.isArray(v) && Array.isArray(s)) return s.length && v.length ? shapeProblems(`${path}[]`, v[0], s[0], open) : [];
  if (type(v) !== "object" || open || MAPS.has(path)) return [];
  const out: string[] = [];
  const vo = v as Record<string, unknown>;
  const so = s as Record<string, unknown>;
  const optional = OPTIONAL[path] ?? [];
  for (const k of Object.keys(so)) if (!(k in vo) && !optional.includes(k)) out.push(`${path}.${k} is missing`);
  for (const k of Object.keys(vo)) {
    if (!(k in so)) {
      if (!optional.includes(k)) out.push(`${path}.${k} is not in the sample`);
      continue;
    }
    out.push(...shapeProblems(`${path}.${k}`, vo[k], so[k], false));
  }
  return out;
}

/** Result paths that are maps (keys chosen by the host or the device, not fixed field names). */
const MAPS = new Set(["net.fetch.headers", "system.cpuLimits.get.coreTypeMaxMhz", "system.cpuLimits.get.coreTypeRange", "system.epp.get.byType"]);

/** Methods whose results are free-form JSON (any value) or maps with plugin-chosen keys. */
const FREE_FORM = new Set(["storage.get", "steam.call", "steam.store.get", "settings.get", "session.env.read", "plugin.asset.read", "fs.read", "fs.home.read", "fs.system.read"]);

for (const mode of MODES) {
  describe(`shared broker fixtures, ${mode} mode`, () => {
    test("replay: every results.json sample reaches the plugin unchanged", async () => {
      const out = await once(`replay-${mode}`, () => replayRun(mode));
      const methods = [...new Set(sdkCalls.map((c) => c.m))];
      assert.equal(out.length, methods.length);
      assert.equal(methods.length, Object.keys(results).length, "sdk-calls.json and results.json name the same methods");
      out.forEach((o, i) => {
        const m = methods[i]!;
        assert.ok(o.ok, `${m}: ${o.ok ? "" : `${o.code} ${o.message}`}`);
        assert.deepEqual(o.v, results[m], m);
      });
    });

    test("fakes: results have the canonical shapes of results.json", async () => {
      const out = await once(`fakes-${mode}`, () => fakesRun(mode));
      const problems: string[] = [];
      out.forEach((o, i) => {
        const m = sdkCalls[i]!.m;
        if (o.ok) problems.push(...shapeProblems(m, o.v, results[m], FREE_FORM.has(m)));
      });
      assert.deepEqual(problems, []);
    });

    test("fakes: the refusals are the ones the rules require for this call sequence", async () => {
      const out = await once(`fakes-${mode}`, () => fakesRun(mode));
      const refused = out.map((o, i) => [i, sdkCalls[i]!.m, o.ok ? "ok" : o.code] as const).filter(([, , c]) => c !== "ok");
      assert.deepEqual(
        refused.map(([, m, c]) => `${m} ${c}`),
        [
          // `fs.delete a.txt` ran just before: the file is gone.
          "fs.stat ENOENT",
          // 1 toast per second (the manual clock does not move).
          "toasts.show ERATE",
          // No user action: launch, clipboard and the open-URL sheet need one (§5.3).
          "steam.apps.launch EPERM",
          // steam.gamefiles.find allows 1 call per second.
          "steam.gamefiles.find ERATE",
          "steam.storage.clear EPERM",
          // balance -2 is outside this device's [0, 1]: refused, never clamped (§11.3).
          "system.socBalance.set EINVAL",
          "clipboard.write EPERM",
          "ui.openUrl EPERM",
          // The sample has no manifest `backend` and declares no action (§3.3).
          "backend.call EPERM",
          "actions.run EPERM",
        ],
      );
    });

    test("fakes: state changes are visible through later calls", async () => {
      const out = await once(`fakes-${mode}`, () => fakesRun(mode));
      const at = (m: string, n = 0) => out.filter((_, i) => sdkCalls[i]!.m === m)[n]!;
      assert.deepEqual(at("storage.keys").v, []);
      assert.equal(at("fs.read", 0).v, "hi");
      assert.equal(at("fs.read", 1).v, "x".repeat(1024));
      assert.equal(at("fs.read", 2).v, "AAEC");
      assert.deepEqual(at("fs.list", 0).v.map((e: { name: string }) => e.name), ["a.bin", "a.txt", "art", "big.log", "log.txt", "sub"]);
      assert.equal(at("fs.home.read", 1).v, "[general]\nvsync=0\n");
      assert.deepEqual(at("net.fetch", 0).v, { status: 200, headers: { "content-type": "application/json", "x-trace": "1" }, body: '{"ok":true}', bodyEncoding: "utf8" });
      assert.deepEqual(at("net.fetch", 3).v.saved, { path: "downloads/big.bin", size: 4 });
      assert.deepEqual(at("steam.apps.launchOptions.get").v, { text: "XESS=0 %command% -dx11", managed: { vars: { XESS: "0" }, args: ["-dx11"] }, warnings: [] });
      assert.deepEqual(at("steam.apps.launchOptions.set").v, { text: "XESS=1 %command% -dx12" });
      assert.deepEqual(at("steam.gamefiles.find", 0).v, { files: [{ path: "game/bin/win64/libxess.dll", size: 3 }], truncated: false });
      assert.deepEqual(at("steam.gamefiles.fileVersion").v, { fileVersion: "1.2.3.4", productVersion: "1.2.0.0" });
      assert.deepEqual(at("steam.gamefiles.read", 1).v, { data: "line 1\nline 2\n", encoding: "utf8", offset: 0, size: 14 });
      assert.deepEqual(at("steam.call", 0).v, { appid: 570, resolution: "Default" });
      assert.deepEqual(at("steam.call", 1).v, { sOSName: "SteamOS" }, "never-list keys are left out");
      assert.equal(at("steam.store.get").v, 2);
      assert.deepEqual(at("session.env.read", 0).v, { VK_DRIVER_FILES: "/usr/share/vulkan/icd.d/radeon_icd.x86_64.json" });
      assert.deepEqual(at("ui.confirm", 0).v, true);
      assert.deepEqual(at("ui.confirm", 1).v, false);
      assert.deepEqual(at("ui.modal.open").v, { modalId: "m:1" });
    });
  });
}

describe("shared broker fixtures: native and vm modes are identical", { skip: NATIVE_SKIP }, () => {
  test("replay outcomes", async () => {
    assert.deepEqual(await once("replay-native", () => replayRun("native")), await once("replay-vm", () => replayRun("vm")));
  });
  test("in-memory fake outcomes, call by call", async () => {
    assert.deepEqual(await once("fakes-native", () => fakesRun("native")), await once("fakes-vm", () => fakesRun("vm")));
  });
});
