// SPDX-License-Identifier: MIT
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { beforeEach, describe, test } from "node:test";
import { fileURLToPath } from "node:url";
import { asset, call, ERROR_CODES, host, HostError, isHostError, log, runtime, type HardwareRule } from "@bathysphere/sdk";
import { FakeBathys, hostError } from "./helpers/fake-bathys.js";

const repo = join(dirname(fileURLToPath(import.meta.url)), "..", "..", "..");

let fake: FakeBathys;

beforeEach(() => {
  fake = new FakeBathys().install();
});

/** Calls `fn`, then returns the single broker call it made. */
async function oneCall(fn: () => Promise<unknown>, result: unknown = {}): Promise<{ method: string; params: Record<string, unknown>; value: unknown }> {
  const before = fake.calls.length;
  const respondAll = new Proxy({}, { get: () => () => result });
  fake.responders = respondAll as any;
  const value = await fn();
  const made = fake.calls.slice(before);
  assert.equal(made.length, 1, `expected one call, got ${made.map((c) => c.method).join(", ")}`);
  return { ...made[0]!, value };
}

/** Method names of the SPEC §5.3 code block (each `;`-separated entry starts with its name). */
function specMethods(): string[] {
  const spec = readFileSync(join(repo, "docs", "spec", "SPEC.md"), "utf8");
  const section = spec.slice(spec.indexOf("### 5.3 Broker methods"));
  const block = section.split("```")[1]!;
  return block
    .split("\n")
    .flatMap((line) => line.split(" ; "))
    .map((entry) => /^\s*([a-zA-Z][a-zA-Z.]*)\s/.exec(entry)?.[1])
    .filter((m): m is string => m !== undefined);
}

const HW_STATE = {
  provider: { name: "oxp3-hw", version: "1.0.0", device: "oxp-x1", api: "1", state: "ok" },
  knobs: [
    { knob: "boost", backend: "provider", available: true, owner: "self", lease: "com.example.tuner", overridden: false, lastReadBack: "ok" },
    { knob: "tdp", backend: "steamos-manager", available: true, owner: "steam", overridden: false },
    { knob: "epp", backend: "none", available: false, owner: "none", overridden: false, reason: "power-profiles-daemon runs" },
  ],
};
const RULE: HardwareRule = { id: "battery-saver", when: { power: "battery", batteryBelow: 30 }, set: { energy: "power-saver", fan: "quiet", boost: { mode: "off" } } };
const GAME_RULE: HardwareRule = {
  id: "game-1000",
  when: { app: 1000, power: "ac" },
  set: {
    boost: { mode: "manual", watts: 25 },
    epp: { p: "performance" },
    cpuLimits: { maxPerfPct: 90 },
    socBalance: { balance: 1, offset: 0 },
    gpuRange: { minMhz: 800, maxMhz: 2000 },
    chargeBehaviour: "auto",
  },
};

describe("every broker method of SPEC §5.3", () => {
  // [description, invocation, expected method, expected params, scripted result, expected return]
  const B64 = "AAEC/w==";
  const BYTES = new Uint8Array([0, 1, 2, 255]);
  const lo = { text: "XESS=1 %command% -dx12", managed: { vars: { XESS: "1" }, args: ["-dx12"] }, warnings: [] };
  const cases: Array<[string, () => Promise<unknown>, string, Record<string, unknown>, unknown, unknown]> = [
    ["plugin.info", () => host.plugin.info(), "plugin.info", {}, { id: "x", version: "1", dataDir: "(virtual)", layers: {} }, { id: "x", version: "1", dataDir: "(virtual)", layers: {} }],
    ["plugin.asset.read", () => host.plugin.asset.read("i18n/de.json"), "plugin.asset.read", { path: "i18n/de.json", encoding: "utf8" }, "{}", "{}"],
    ["plugin.asset.read base64", () => host.plugin.asset.read("assets/a.png", "base64"), "plugin.asset.read", { path: "assets/a.png", encoding: "base64" }, B64, B64],
    ["plugin.asset.readBytes", () => host.plugin.asset.readBytes("assets/a.png"), "plugin.asset.read", { path: "assets/a.png", encoding: "base64" }, B64, BYTES],
    ["plugin.asset.json", () => host.plugin.asset.json("i18n/de.json"), "plugin.asset.read", { path: "i18n/de.json", encoding: "utf8" }, '{"hi":"Hallo"}', { hi: "Hallo" }],
    ["settings.get", () => host.settings.get(), "settings.get", {}, { a: 1 }, { a: 1 }],
    ["storage.get", () => host.storage.get("k"), "storage.get", { key: "k" }, { n: [1, 2] }, { n: [1, 2] }],
    ["storage.get null", () => host.storage.get("absent"), "storage.get", { key: "absent" }, null, null],
    ["storage.set", () => host.storage.set("k", { a: [1, "b", null, true] }), "storage.set", { key: "k", value: { a: [1, "b", null, true] } }, {}, undefined],
    ["storage.set null", () => host.storage.set("k", null), "storage.set", { key: "k", value: null }, {}, undefined],
    ["storage.delete", () => host.storage.delete("k"), "storage.delete", { key: "k" }, {}, undefined],
    ["storage.keys", () => host.storage.keys(), "storage.keys", {}, ["a", "b"], ["a", "b"]],
    ["secrets.get", () => host.secrets.get("token"), "secrets.get", { key: "token" }, "s3cret", "s3cret"],
    ["secrets.set", () => host.secrets.set("token", "v"), "secrets.set", { key: "token", value: "v" }, {}, undefined],
    ["secrets.delete", () => host.secrets.delete("token"), "secrets.delete", { key: "token" }, {}, undefined],
    ["fs.read", () => host.fs.read("notes.txt"), "fs.read", { path: "notes.txt", encoding: "utf8" }, "hello", "hello"],
    ["fs.read base64", () => host.fs.read("a.bin", "base64"), "fs.read", { path: "a.bin", encoding: "base64" }, { data: B64, encoding: "base64" }, B64],
    ["fs.read range", () => host.fs.read("big.log", { offset: 1024, length: 512 }), "fs.read", { path: "big.log", encoding: "utf8", offset: 1024, length: 512 }, "tail", "tail"],
    ["fs.readBytes", () => host.fs.readBytes("a.bin"), "fs.read", { path: "a.bin", encoding: "base64" }, B64, BYTES],
    ["fs.readBytes range", () => host.fs.readBytes("a.bin", { offset: 0, length: 4 }), "fs.read", { path: "a.bin", encoding: "base64", offset: 0, length: 4 }, B64, BYTES],
    ["fs.write text", () => host.fs.write("n.txt", "hi"), "fs.write", { path: "n.txt", data: "hi", encoding: "utf8" }, {}, undefined],
    ["fs.write base64 text", () => host.fs.write("n.bin", B64, "base64"), "fs.write", { path: "n.bin", data: B64, encoding: "base64" }, {}, undefined],
    ["fs.write bytes", () => host.fs.write("n.bin", BYTES), "fs.write", { path: "n.bin", data: B64, encoding: "base64" }, {}, undefined],
    ["fs.write ArrayBuffer", () => host.fs.write("n.bin", BYTES.slice().buffer), "fs.write", { path: "n.bin", data: B64, encoding: "base64" }, {}, undefined],
    ["fs.write append", () => host.fs.write("log.txt", "line\n", { append: true }), "fs.write", { path: "log.txt", data: "line\n", encoding: "utf8", append: true }, {}, undefined],
    ["fs.write append false", () => host.fs.write("log.txt", "x", { append: false }), "fs.write", { path: "log.txt", data: "x", encoding: "utf8" }, {}, undefined],
    ["fs.append", () => host.fs.append("log.txt", "line\n"), "fs.write", { path: "log.txt", data: "line\n", encoding: "utf8", append: true }, {}, undefined],
    ["fs.append bytes", () => host.fs.append("a.bin", BYTES), "fs.write", { path: "a.bin", data: B64, encoding: "base64", append: true }, {}, undefined],
    ["fs.list", () => host.fs.list(), "fs.list", {}, [{ name: "a", dir: false, size: 3 }, { name: "d", dir: true, size: 0 }], [{ name: "a", dir: false, size: 3 }, { name: "d", dir: true, size: 0 }]],
    ["fs.list dir", () => host.fs.list("sub"), "fs.list", { path: "sub" }, [], []],
    ["fs.delete", () => host.fs.delete("n.txt"), "fs.delete", { path: "n.txt" }, {}, undefined],
    ["fs.stat", () => host.fs.stat("n.txt"), "fs.stat", { path: "n.txt" }, { dir: false, size: 2, modifiedMs: 1700000000000 }, { dir: false, size: 2, modifiedMs: 1700000000000 }],
    ["fs.home.read", () => host.fs.home.read(".cache/xess/status"), "fs.home.read", { path: ".cache/xess/status", encoding: "utf8" }, "ok\n", "ok\n"],
    ["fs.home.read maxBytes", () => host.fs.home.read(".config/a.conf", { maxBytes: 100 }), "fs.home.read", { path: ".config/a.conf", encoding: "utf8", maxBytes: 100 }, "a", "a"],
    ["fs.home.readBytes", () => host.fs.home.readBytes(".config/a.bin", { maxBytes: 4 }), "fs.home.read", { path: ".config/a.bin", encoding: "base64", maxBytes: 4 }, B64, BYTES],
    ["fs.home.stat", () => host.fs.home.stat(".config/a"), "fs.home.stat", { path: ".config/a" }, { dir: true, size: 0, modifiedMs: 5 }, { dir: true, size: 0, modifiedMs: 5 }],
    ["fs.system.read", () => host.fs.system.read("/proc/cmdline"), "fs.system.read", { path: "/proc/cmdline", encoding: "utf8" }, "quiet splash\n", "quiet splash\n"],
    ["fs.system.read options", () => host.fs.system.read("/sys/a", { maxBytes: 64, encoding: "utf8" }), "fs.system.read", { path: "/sys/a", encoding: "utf8", maxBytes: 64 }, "x", "x"],
    ["fs.system.readBytes", () => host.fs.system.readBytes("/sys/b", { maxBytes: 4 }), "fs.system.read", { path: "/sys/b", encoding: "base64", maxBytes: 4 }, B64, BYTES],
    ["fs.system.stat", () => host.fs.system.stat("/sys/class/drm"), "fs.system.stat", { path: "/sys/class/drm" }, { dir: true, size: 0, modifiedMs: 9 }, { dir: true, size: 0, modifiedMs: 9 }],
    ["toasts.show title", () => host.toasts.show("Saved"), "toasts.show", { title: "Saved" }, {}, undefined],
    ["toasts.show title+body", () => host.toasts.show("Saved", "3 notes"), "toasts.show", { title: "Saved", body: "3 notes" }, {}, undefined],
    ["toasts.show object", () => host.toasts.show({ title: "T", body: "B", durationMs: 2000 }), "toasts.show", { title: "T", body: "B", durationMs: 2000 }, {}, undefined],
    ["steam.apps.list", () => host.steam.apps.list(), "steam.apps.list", {}, [{ appid: 1, name: "A", installed: true }], [{ appid: 1, name: "A", installed: true }]],
    ["steam.apps.library", () => host.steam.apps.library(), "steam.apps.library", {}, { games: [], tagNames: {} }, { games: [], tagNames: {} }],
    ["steam.apps.library after", () => host.steam.apps.library(570), "steam.apps.library", { after: 570 }, { games: [], tagNames: {} }, { games: [], tagNames: {} }],
    ["steam.apps.list installedOnly", () => host.steam.apps.list({ installedOnly: true }), "steam.apps.list", { installedOnly: true }, [], []],
    ["steam.apps.details", () => host.steam.apps.details(440), "steam.apps.details", { appid: 440 }, { appid: 440, name: "TF2", installed: false, isShortcut: false }, { appid: 440, name: "TF2", installed: false, isShortcut: false }],
    ["steam.apps.current", () => host.steam.apps.current(), "steam.apps.current", {}, null, null],
    ["steam.apps.launch", () => host.steam.apps.launch(440), "steam.apps.launch", { appid: 440 }, {}, undefined],
    ["steam.apps.launchOptions.get", () => host.steam.apps.launchOptions.get(1000), "steam.apps.launchOptions.get", { appid: 1000 }, lo, lo],
    [
      "steam.apps.launchOptions.set",
      () => host.steam.apps.launchOptions.set(1000, { vars: { XESS: "1", XESS_LOG: null }, args: { add: ["-dx12"], remove: ["-dx11"] } }),
      "steam.apps.launchOptions.set",
      { appid: 1000, vars: { XESS: "1", XESS_LOG: null }, args: { add: ["-dx12"], remove: ["-dx11"] } },
      { text: "XESS=1 %command% -dx12" },
      { text: "XESS=1 %command% -dx12" },
    ],
    ["steam.apps.launchOptions.set vars only", () => host.steam.apps.launchOptions.set(1000, { vars: { MESA: "x" } }), "steam.apps.launchOptions.set", { appid: 1000, vars: { MESA: "x" } }, { text: "MESA=x %command%" }, { text: "MESA=x %command%" }],
    [
      "steam.gamefiles.find",
      () => host.steam.gamefiles.find(1000, "install", ["*.dll", "libxess*"], { depth: 4, max: 5000 }),
      "steam.gamefiles.find",
      { appid: 1000, root: "install", names: ["*.dll", "libxess*"], depth: 4, max: 5000 },
      { files: [{ path: "bin/libxess.dll", size: 9 }], truncated: false },
      { files: [{ path: "bin/libxess.dll", size: 9 }], truncated: false },
    ],
    ["steam.gamefiles.find one name", () => host.steam.gamefiles.find(1000, "prefix", "*.ini"), "steam.gamefiles.find", { appid: 1000, root: "prefix", names: ["*.ini"] }, { files: [], truncated: true }, { files: [], truncated: true }],
    ["steam.gamefiles.stat", () => host.steam.gamefiles.stat(1000, "install", "bin/game.exe"), "steam.gamefiles.stat", { appid: 1000, root: "install", path: "bin/game.exe" }, { dir: false, size: 7, modifiedMs: 1 }, { dir: false, size: 7, modifiedMs: 1 }],
    [
      "steam.gamefiles.read",
      () => host.steam.gamefiles.read(1000, "prefix", "drive_c/game/log.txt", { fromEnd: true, maxBytes: 4096 }),
      "steam.gamefiles.read",
      { appid: 1000, root: "prefix", path: "drive_c/game/log.txt", maxBytes: 4096, fromEnd: true, encoding: "utf8" },
      { data: "end", encoding: "utf8", offset: 10, size: 13 },
      { data: "end", encoding: "utf8", offset: 10, size: 13 },
    ],
    [
      "steam.gamefiles.readBytes",
      () => host.steam.gamefiles.readBytes(1000, "install", "a.bin", { offset: 2 }),
      "steam.gamefiles.read",
      { appid: 1000, root: "install", path: "a.bin", offset: 2, encoding: "base64" },
      { data: B64, encoding: "base64", offset: 2, size: 6 },
      { data: BYTES, encoding: "base64", offset: 2, size: 6 },
    ],
    ["steam.gamefiles.fileVersion", () => host.steam.gamefiles.fileVersion(1000, "install", "bin/game.exe"), "steam.gamefiles.fileVersion", { appid: 1000, root: "install", path: "bin/game.exe" }, { fileVersion: "1.2.3.4", productVersion: "1.2.0.0" }, { fileVersion: "1.2.3.4", productVersion: "1.2.0.0" }],
    ["steam.gamefiles.fileVersion null", () => host.steam.gamefiles.fileVersion(1000, "install", "readme.txt"), "steam.gamefiles.fileVersion", { appid: 1000, root: "install", path: "readme.txt" }, null, null],
    ["steam.texts.get", () => host.steam.texts.get(["Generic_Close"]), "steam.texts.get", { keys: ["Generic_Close"] }, { texts: { Generic_Close: "Close" } }, { Generic_Close: "Close" }],
    ["steam.user.current", () => host.steam.user.current(), "steam.user.current", {}, { steamid: "76561197960287930", persona: "gaben" }, { steamid: "76561197960287930", persona: "gaben" }],
    ["steam.artwork.set asset", () => host.steam.artwork.set(440, "hero", asset("assets/hero.png")), "steam.artwork.set", { appid: 440, kind: "hero", path: "asset:assets/hero.png" }, {}, undefined],
    ["steam.artwork.set files", () => host.steam.artwork.set(440, "grid", "art/grid.jpg"), "steam.artwork.set", { appid: 440, kind: "grid", path: "art/grid.jpg" }, {}, undefined],
    ["steam.storage.usage", () => host.steam.storage.usage("compatData"), "steam.storage.usage", { kind: "compatData" }, { apps: [{ appid: 440, bytes: 9 }] }, [{ appid: 440, bytes: 9 }]],
    ["steam.storage.clear", () => host.steam.storage.clear("shaderCache", [440]), "steam.storage.clear", { kind: "shaderCache", appids: [440] }, { appids: [440], bytes: 9 }, { appids: [440], bytes: 9 }],
    ["steam.movies.set", () => host.steam.movies.set("suspend", "movies/a.webm"), "steam.movies.set", { movie: "suspend", path: "movies/a.webm" }, {}, undefined],
    ["steam.movies.reset", () => host.steam.movies.reset("boot"), "steam.movies.reset", { movie: "boot" }, {}, undefined],
    ["steam.artwork.reset", () => host.steam.artwork.reset(440, "logo"), "steam.artwork.reset", { appid: 440, kind: "logo" }, {}, undefined],
    ["system.info", () => host.system.info(), "system.info", {}, { vendor: "Valve", steamos: true }, { vendor: "Valve", steamos: true }],
    ["system.sensors.read", () => host.system.sensors.read(), "system.sensors.read", {}, { cpuTempC: 51.5 }, { cpuTempC: 51.5 }],
    ["system.sensors.read gpuClocks", () => host.system.sensors.read({ gpuClocks: true }), "system.sensors.read", { gpuClocks: true }, { gpu: { curMhz: 1600 } }, { gpu: { curMhz: 1600 } }],
    ["system.tdp.get", () => host.system.tdp.get(), "system.tdp.get", {}, { watts: 15, min: 3, max: 15 }, { watts: 15, min: 3, max: 15 }],
    ["system.tdp.set", () => host.system.tdp.set(10), "system.tdp.set", { watts: 10 }, {}, undefined],
    ["system.gpu.get", () => host.system.gpu.get(), "system.gpu.get", {}, { level: "auto", levels: ["auto", "manual"] }, { level: "auto", levels: ["auto", "manual"] }],
    ["system.gpu.set", () => host.system.gpu.set("auto"), "system.gpu.set", { level: "auto" }, {}, undefined],
    ["system.gpu.set clock", () => host.system.gpu.set("manual", 1200), "system.gpu.set", { level: "manual", clockMhz: 1200 }, {}, undefined],
    ["system.profile.get", () => host.system.profile.get(), "system.profile.get", {}, { profile: "balanced", available: ["balanced"] }, { profile: "balanced", available: ["balanced"] }],
    ["system.profile.set", () => host.system.profile.set("power-saver"), "system.profile.set", { profile: "power-saver" }, {}, undefined],
    ["system.cpuBoost.get", () => host.system.cpuBoost.get(), "system.cpuBoost.get", {}, { enabled: true }, { enabled: true }],
    ["system.cpuBoost.set", () => host.system.cpuBoost.set(false), "system.cpuBoost.set", { enabled: false }, {}, undefined],
    [
      "system.power.conflicts",
      () => host.system.power.conflicts(),
      "system.power.conflicts",
      {},
      [{ id: "tuned", name: "TuneD", kind: "cpu", unit: "tuned.service", active: true, how: "Stop it" }],
      [{ id: "tuned", name: "TuneD", kind: "cpu", unit: "tuned.service", active: true, how: "Stop it" }],
    ],
    ["system.chargeLimit.get", () => host.system.chargeLimit.get(), "system.chargeLimit.get", {}, { percent: 80, min: 50, max: 100 }, { percent: 80, min: 50, max: 100 }],
    ["system.chargeLimit.set", () => host.system.chargeLimit.set(85), "system.chargeLimit.set", { percent: 85 }, {}, undefined],
    ["system.chargeBehaviour.get", () => host.system.chargeBehaviour.get(), "system.chargeBehaviour.get", {}, { value: "auto", available: ["auto", "inhibit-charge-awake"] }, { value: "auto", available: ["auto", "inhibit-charge-awake"] }],
    ["system.chargeBehaviour.set", () => host.system.chargeBehaviour.set("inhibit-charge-awake"), "system.chargeBehaviour.set", { value: "inhibit-charge-awake" }, {}, undefined],
    ["system.hardware.get", () => host.system.hardware.get(), "system.hardware.get", {}, HW_STATE, HW_STATE],
    ["system.hardware.release all", () => host.system.hardware.release(), "system.hardware.release", {}, {}, undefined],
    ["system.hardware.release knobs", () => host.system.hardware.release(["boost", "fan"]), "system.hardware.release", { knobs: ["boost", "fan"] }, {}, undefined],
    ["system.gpu.powerProfile.get", () => host.system.gpu.powerProfile.get(), "system.gpu.powerProfile.get", {}, { profile: "3d_full_screen", available: ["3d_full_screen", "video"] }, { profile: "3d_full_screen", available: ["3d_full_screen", "video"] }],
    ["system.gpu.powerProfile.set", () => host.system.gpu.powerProfile.set("video"), "system.gpu.powerProfile.set", { profile: "video" }, {}, undefined],
    ["system.gpu.range.get", () => host.system.gpu.range.get(), "system.gpu.range.get", {}, { minMhz: 400, maxMhz: 2000, floorMhz: 200, ceilMhz: 2200 }, { minMhz: 400, maxMhz: 2000, floorMhz: 200, ceilMhz: 2200 }],
    ["system.gpu.range.set", () => host.system.gpu.range.set({ minMhz: 600, maxMhz: 1800 }), "system.gpu.range.set", { minMhz: 600, maxMhz: 1800 }, {}, undefined],
    ["system.cpuGovernor.get", () => host.system.cpuGovernor.get(), "system.cpuGovernor.get", {}, { governor: "schedutil", available: ["schedutil", "powersave"] }, { governor: "schedutil", available: ["schedutil", "powersave"] }],
    ["system.cpuGovernor.set", () => host.system.cpuGovernor.set("powersave"), "system.cpuGovernor.set", { governor: "powersave" }, {}, undefined],
    ["system.energy.get", () => host.system.energy.get(), "system.energy.get", {}, { profile: "balanced", available: ["power-saver", "balanced"], held: false }, { profile: "balanced", available: ["power-saver", "balanced"], held: false }],
    ["system.energy.set", () => host.system.energy.set("power-saver"), "system.energy.set", { profile: "power-saver" }, {}, undefined],
    [
      "system.boost.get",
      () => host.system.boost.get(),
      "system.boost.get",
      {},
      { mode: "follow", modes: ["off", "follow", "manual"], watts: 20, offsetW: 2, min: 10, max: 30, offsetMax: 10, effective: 22 },
      { mode: "follow", modes: ["off", "follow", "manual"], watts: 20, offsetW: 2, min: 10, max: 30, offsetMax: 10, effective: 22 },
    ],
    ["system.boost.set manual", () => host.system.boost.set({ mode: "manual", watts: 25 }), "system.boost.set", { mode: "manual", watts: 25 }, {}, undefined],
    ["system.boost.set follow", () => host.system.boost.set({ mode: "follow", offsetW: 3.5 }), "system.boost.set", { mode: "follow", offsetW: 3.5 }, {}, undefined],
    ["system.boost.set off", () => host.system.boost.set({ mode: "off" }), "system.boost.set", { mode: "off" }, {}, undefined],
    ["system.epp.get", () => host.system.epp.get(), "system.epp.get", {}, { byType: { p: "balance_performance" }, types: ["p"], available: ["power", "balance_performance"] }, { byType: { p: "balance_performance" }, types: ["p"], available: ["power", "balance_performance"] }],
    ["system.epp.set", () => host.system.epp.set({ p: "power", e: "power" }), "system.epp.set", { byType: { p: "power", e: "power" } }, {}, undefined],
    [
      "system.cpuLimits.get",
      () => host.system.cpuLimits.get(),
      "system.cpuLimits.get",
      {},
      { maxPerfPct: 100, minPerfPct: 0, maxPerfPctMin: 20, coreTypeMaxMhz: { p: 4800 }, coreTypeRange: { p: [400, 4800] } },
      { maxPerfPct: 100, minPerfPct: 0, maxPerfPctMin: 20, coreTypeMaxMhz: { p: 4800 }, coreTypeRange: { p: [400, 4800] } },
    ],
    ["system.cpuLimits.set", () => host.system.cpuLimits.set({ maxPerfPct: 80, coreTypeMaxMhz: { p: 3000 } }), "system.cpuLimits.set", { maxPerfPct: 80, coreTypeMaxMhz: { p: 3000 } }, {}, undefined],
    ["system.cpuLimits.set min", () => host.system.cpuLimits.set({ minPerfPct: 10 }), "system.cpuLimits.set", { minPerfPct: 10 }, {}, undefined],
    [
      "system.socBalance.get",
      () => host.system.socBalance.get(),
      "system.socBalance.get",
      {},
      { balance: 0, offset: 0, balanceMin: -10, balanceMax: 10, offsetMax: 5, active: true },
      { balance: 0, offset: 0, balanceMin: -10, balanceMax: 10, offsetMax: 5, active: true },
    ],
    ["system.socBalance.set", () => host.system.socBalance.set({ balance: -2, offset: 1 }), "system.socBalance.set", { balance: -2, offset: 1 }, {}, undefined],
    ["system.fan.get", () => host.system.fan.get(), "system.fan.get", {}, { mode: "auto", modes: ["auto", "quiet", "max"], reverted: "temperature" }, { mode: "auto", modes: ["auto", "quiet", "max"], reverted: "temperature" }],
    ["system.fan.set", () => host.system.fan.set("quiet"), "system.fan.set", { mode: "quiet" }, {}, undefined],
    ["system.profiles.get", () => host.system.profiles.get(), "system.profiles.get", {}, { rules: [RULE], active: { rule: "battery-saver", failed: [] } }, { rules: [RULE], active: { rule: "battery-saver", failed: [] } }],
    ["system.profiles.set", () => host.system.profiles.set([RULE, GAME_RULE]), "system.profiles.set", { rules: [RULE, GAME_RULE] }, {}, undefined],
    ["system.profiles.set empty", () => host.system.profiles.set([]), "system.profiles.set", { rules: [] }, {}, undefined],
    ["system.profiles.clear", () => host.system.profiles.clear(), "system.profiles.clear", {}, {}, undefined],
    ["steam.home.suggest", () => host.steam.home.suggest(570, "Because you played Portal 2"), "steam.home.suggest", { appid: 570, text: "Because you played Portal 2" }, {}, undefined],
    ["steam.home.clear", () => host.steam.home.clear(), "steam.home.clear", {}, {}, undefined],
    ["system.bluetooth.get", () => host.system.bluetooth.get(), "system.bluetooth.get", {}, { available: true, powered: true, devices: [] }, { available: true, powered: true, devices: [] }],
    ["system.bluetooth.set", () => host.system.bluetooth.set(false), "system.bluetooth.set", { powered: false }, {}, undefined],
    ["system.bluetooth.connect", () => host.system.bluetooth.connect("A0:AB:51:00:00:01", true), "system.bluetooth.connect", { address: "A0:AB:51:00:00:01", connected: true }, {}, undefined],
    ["display.look.set", () => host.display.look.set("warm"), "display.look.set", { id: "warm" }, {}, undefined],
    ["display.look.clear", () => host.display.look.clear(), "display.look.clear", {}, {}, undefined],
    ["session.env.read", () => host.session.env.read("steam"), "session.env.read", { source: "steam" }, { VK_DRIVER_FILES: "/x.json" }, { VK_DRIVER_FILES: "/x.json" }],
    ["systemd.user.units", () => host.systemd.user.units(), "systemd.user.units", {}, [{ unit: "a.service", load: "loaded", active: "inactive", file: "" }], [{ unit: "a.service", load: "loaded", active: "inactive", file: "" }]],
    ["clipboard.write", () => host.clipboard.write("copied"), "clipboard.write", { text: "copied" }, {}, undefined],
    ["steam.call", () => host.steam.call("Apps.GetResolutionOverrideForApp", 440, "x"), "steam.call", { method: "Apps.GetResolutionOverrideForApp", args: [440, "x"] }, ["1280x800"], ["1280x800"]],
    ["steam.call no args", () => host.steam.call("System.GetSystemInfo"), "steam.call", { method: "System.GetSystemInfo", args: [] }, { a: 1 }, { a: 1 }],
    ["steam.store.get", () => host.steam.store.get("appStore", "m_mapApps.size"), "steam.store.get", { store: "appStore", path: "m_mapApps.size" }, 5, 5],
    ["steam.unregister", () => host.steam.unregister(3), "steam.unregister", { handle: 3 }, {}, undefined],
    ["ui.refresh", () => host.ui.refresh("panel", "main", 3), "ui.refresh", { surface: "panel", id: "main", inst: 3 }, {}, undefined],
    ["ui.refresh ref", () => host.ui.refresh({ surface: "quickAccessTab", id: "qam", inst: 0 }), "ui.refresh", { surface: "quickAccessTab", id: "qam", inst: 0 }, {}, undefined],
    ["ui.refresh route", () => host.ui.refresh("route", "big", 2), "ui.refresh", { surface: "route", id: "big", inst: 2 }, {}, undefined],
    ["ui.confirm", () => host.ui.confirm({ title: "Delete?", body: "All notes go.", ok: "Delete", destructive: true }), "ui.confirm", { title: "Delete?", body: "All notes go.", ok: "Delete", destructive: true }, true, true],
    [
      "ui.confirm full",
      () => host.ui.confirm({ title: "T", body: "B", lines: ["a", "b"], ok: "OK", cancel: "Not now", destructive: false }),
      "ui.confirm",
      { title: "T", body: "B", lines: ["a", "b"], ok: "OK", cancel: "Not now" },
      false,
      false,
    ],
    ["ui.details", () => host.ui.details({ title: "About", body: "Version 1", lines: ["x"] }), "ui.details", { title: "About", body: "Version 1", lines: ["x"] }, {}, undefined],
    ["ui.modal.close", () => host.ui.modal.close("m:1"), "ui.modal.close", { modalId: "m:1" }, {}, undefined],
    ["ui.openUrl", () => host.ui.openUrl("https://store.steampowered.com/app/570"), "ui.openUrl", { url: "https://store.steampowered.com/app/570" }, { opened: true }, true],
    ["ui.navigate", () => host.ui.navigate("/notes/570"), "ui.navigate", { path: "/notes/570" }, {}, undefined],
    ["ui.styles", () => host.ui.styles([".a { color: red }"]), "ui.styles", { sheets: [".a { color: red }"] }, {}, undefined],
    [
      "ui.ref",
      () => host.ui.ref({ surface: "route", id: "board", inst: 3 }, "strip", "scrollTo", { left: 40.5 }),
      "ui.ref",
      { surface: "route", id: "board", inst: 3, key: "strip", op: "scrollTo", args: { left: 40.5 } },
      {},
      undefined,
    ],
    ["backend.call", () => host.backend.call("get", 1, null), "backend.call", { method: "get", args: [1, null] }, { a: null }, { a: null }],
    ["actions.run", () => host.actions.run("ntp-on"), "actions.run", { id: "ntp-on" }, { code: 0, stdout: "", stderr: "", truncated: false }, { code: 0, stdout: "", stderr: "", truncated: false }],
    ["events.subscribe", () => host.events.subscribe(["app.started"]), "events.subscribe", { names: ["app.started"] }, {}, undefined],
    ["raw call", () => call("future.method", { x: 1 }), "future.method", { x: 1 }, { y: 2 }, { y: 2 }],
    ["host.call", () => host.call("plugin.info"), "plugin.info", {}, { id: "z" }, { id: "z" }],
  ];

  beforeEach(() => {
    // Every event the cases subscribe to is allowed by this manifest.
    fake.manifest = { ...fake.manifest, permissions: ["storage", "steam.apps.read"] };
  });

  for (const [name, invoke, method, params, result, expected] of cases) {
    test(name, async () => {
      const c = await oneCall(invoke, result);
      assert.equal(c.method, method);
      assert.deepEqual(c.params, params);
      assert.deepEqual(c.value, expected);
    });
  }

  test("the case table covers every method of the SPEC §5.3 code block", () => {
    const spec = specMethods();
    assert.ok(spec.length >= 59, `parsed only ${spec.length} methods from SPEC.md`);
    assert.ok(spec.includes("system.profiles.clear") && spec.includes("fs.system.stat") && spec.includes("system.hardware.release"));
    assert.ok(spec.includes("ui.openUrl") && spec.includes("plugin.info") && spec.includes("steam.gamefiles.fileVersion"));
    const covered = new Set(cases.map((c) => c[2]));
    covered.add("net.fetch"); // fetch.test.ts
    covered.add("ui.modal.open"); // plugin.test.ts (needs definePlugin)
    assert.deepEqual(spec.filter((m) => !covered.has(m)), []);
  });
});

describe("errors", () => {
  test("bridge rejections become HostError with code, message and method", async () => {
    for (const code of ERROR_CODES) {
      fake.respond("storage.get", () => {
        throw hostError(code, `failed with ${code}`);
      });
      await assert.rejects(host.storage.get("k"), (e: unknown) => {
        assert.ok(e instanceof HostError);
        assert.equal(e.code, code);
        assert.equal(e.message, `failed with ${code}`);
        assert.equal(e.method, "storage.get");
        assert.equal(e.name, "HostError");
        assert.ok(isHostError(e, code));
        return true;
      });
    }
    assert.ok(ERROR_CODES.includes("ENOENT") && ERROR_CODES.includes("EBUSY"));
  });

  test("unknown or missing codes become EINTERNAL, keeping the original text", async () => {
    fake.respond("system.tdp.get", () => {
      throw hostError("EWEIRD", "odd");
    });
    await assert.rejects(host.system.tdp.get(), (e: any) => e.code === "EINTERNAL" && e.message === "EWEIRD: odd");
    fake.respond("system.tdp.get", () => {
      throw "a string";
    });
    await assert.rejects(host.system.tdp.get(), (e: any) => e.code === "EINTERNAL" && e.message === "a string");
  });

  test("ENOTSUP, ENOENT and EBUSY from the host are passed through", async () => {
    fake.respond("system.tdp.get", () => {
      throw hostError("ENOTSUP", "no TDP control on this device");
    });
    await assert.rejects(host.system.tdp.get(), (e: unknown) => isHostError(e, "ENOTSUP"));
    fake.respond("session.env.read", () => {
      throw hostError("ENOENT", "Steam is not running");
    });
    await assert.rejects(host.session.env.read("steam"), (e: unknown) => isHostError(e, "ENOENT"));
    fake.respond("steam.apps.launchOptions.set", () => {
      throw hostError("EBUSY", "the game is running");
    });
    await assert.rejects(host.steam.apps.launchOptions.set(1, { vars: { XESS: "1" } }), (e: unknown) => isHostError(e, "EBUSY"));
  });

  test("Phase H argument errors reject with EINVAL and make no call", async () => {
    const bad: Array<[string, () => Promise<unknown>]> = [
      ["release non-leased", () => host.system.hardware.release(["tdp" as any])],
      ["release not array", () => host.system.hardware.release("boost" as any)],
      ["fs.system.read path", () => host.fs.system.read(5 as any)],
      ["fs.system.read maxBytes", () => host.fs.system.read("/proc/cmdline", { maxBytes: 0 })],
      ["fs.system.read maxBytes big", () => host.fs.system.read("/proc/cmdline", { maxBytes: 524289 })],
      ["fs.system.stat", () => host.fs.system.stat(undefined as any)],
      ["gpu.range missing", () => host.system.gpu.range.set({ minMhz: 1 } as any)],
      ["gpu.range float", () => host.system.gpu.range.set({ minMhz: 1.5, maxMhz: 2 })],
      ["gpu.range extra", () => host.system.gpu.range.set({ minMhz: 1, maxMhz: 2, x: 1 } as any)],
      ["boost no mode", () => host.system.boost.set({} as any)],
      ["boost watts string", () => host.system.boost.set({ mode: "manual", watts: "25" as any })],
      ["boost extra", () => host.system.boost.set({ mode: "off", pl1: 3 } as any)],
      ["epp not object", () => host.system.epp.set("power" as any)],
      ["epp value", () => host.system.epp.set({ p: 1 as any })],
      ["cpuLimits empty", () => host.system.cpuLimits.set({})],
      ["cpuLimits pct", () => host.system.cpuLimits.set({ maxPerfPct: 101 })],
      ["cpuLimits mhz", () => host.system.cpuLimits.set({ coreTypeMaxMhz: { p: "x" as any } })],
      ["socBalance missing", () => host.system.socBalance.set({ balance: 1 } as any)],
      ["fan", () => host.system.fan.set(2 as any)],
      ["energy", () => host.system.energy.set(null as any)],
      ["governor", () => host.system.cpuGovernor.set(undefined as any)],
      ["powerProfile", () => host.system.gpu.powerProfile.set({} as any)],
      ["chargeBehaviour", () => host.system.chargeBehaviour.set(true as any)],
      ["profiles not array", () => host.system.profiles.set({} as any)],
      ["profiles too many", () => host.system.profiles.set(Array.from({ length: 65 }, (_, i) => ({ id: `r${i}`, when: {}, set: { fan: "auto" } })))],
      ["profiles empty set", () => host.system.profiles.set([{ id: "a", when: {}, set: {} }])],
      ["profiles unknown knob", () => host.system.profiles.set([{ id: "a", when: {}, set: { tdp: 10 } as any }])],
      ["profiles bad power", () => host.system.profiles.set([{ id: "a", when: { power: "usb" as any }, set: { fan: "auto" } }])],
      ["profiles battery range", () => host.system.profiles.set([{ id: "a", when: { batteryBelow: 60 }, set: { fan: "auto" } }])],
      ["profiles appid", () => host.system.profiles.set([{ id: "a", when: { app: 0 }, set: { fan: "auto" } }])],
      ["profiles nested boost", () => host.system.profiles.set([{ id: "a", when: {}, set: { boost: { watts: 3 } as any } }])],
      ["profiles no id", () => host.system.profiles.set([{ when: {}, set: { fan: "auto" } } as any])],
    ];
    for (const [name, fn] of bad) {
      let p: Promise<unknown> | undefined;
      assert.doesNotThrow(() => {
        p = fn();
      }, name);
      await assert.rejects(p!, (e: unknown) => isHostError(e, "EINVAL"), name);
    }
    assert.equal(fake.calls.length, 0);
  });

  test("argument errors reject (never throw synchronously) with EINVAL and make no call", async () => {
    const bad: Array<() => Promise<unknown>> = [
      () => host.storage.get(1 as any),
      () => host.storage.set("k", undefined as any),
      () => host.storage.set("k", { f: () => 1 } as any),
      () => host.storage.set("k", NaN),
      () => host.secrets.set("k", 5 as any),
      () => host.plugin.asset.read(5 as any),
      () => host.plugin.asset.read("a", "latin1" as any),
      () => host.fs.read(undefined as any),
      () => host.fs.read("a", { offset: -1 }),
      () => host.fs.read("a", { length: 0 }),
      () => host.fs.read("a", { offset: 1.5 }),
      () => host.fs.read("a", "nope" as any),
      () => host.fs.readBytes("a", { length: "1" as any }),
      () => host.fs.write("p", 5 as any),
      () => host.fs.write("p", "x", "latin1" as any),
      () => host.fs.write("p", "x", { append: "yes" as any }),
      () => host.fs.home.read(".config/a", { maxBytes: 524289 }),
      () => host.fs.home.read(".config/a", { maxBytes: 0 }),
      () => host.fs.home.stat(1 as any),
      () => host.toasts.show({} as any),
      () => host.toasts.show({ title: "t", durationMs: "long" } as any),
      () => host.steam.apps.details("440" as any),
      () => host.steam.apps.details(0),
      () => host.steam.apps.details(4294967296),
      () => host.steam.apps.details(1.5),
      () => host.steam.apps.list({ installedOnly: 1 as any }),
      () => host.steam.apps.launchOptions.get(-1),
      () => host.steam.apps.launchOptions.set(1, { vars: { XESS: 1 as any } }),
      () => host.steam.apps.launchOptions.set(1, { args: { add: "-dx12" as any } }),
      () => host.steam.apps.launchOptions.set(1, { extra: true } as any),
      () => host.steam.apps.launchOptions.set(1, null as any),
      () => host.steam.gamefiles.find(1, "home" as any, ["*"]),
      () => host.steam.gamefiles.find(1, "install", [5] as any),
      () => host.steam.gamefiles.find(1, "install", ["*"], { depth: 11 }),
      () => host.steam.gamefiles.find(1, "install", ["*"], { max: 20001 }),
      () => host.steam.gamefiles.read(1, "install", "a", { maxBytes: 262145 }),
      () => host.steam.gamefiles.read(1, "install", "a", { fromEnd: 1 as any }),
      () => host.steam.gamefiles.stat(1, "install", 5 as any),
      () => host.steam.artwork.set(1, "hero", new Uint8Array() as any),
      () => host.steam.artwork.set(1, "banner" as any, "a.png"),
      () => host.system.tdp.set(Infinity),
      () => host.system.gpu.set("manual", "fast" as any),
      () => host.system.cpuBoost.set("on" as any),
      () => host.system.sensors.read({ gpuClocks: "yes" as any }),
      () => host.session.env.read("system" as any),
      () => host.steam.call(7 as any),
      () => host.ui.refresh("panel", "main", undefined as any),
      () => host.ui.refresh("modal" as any, "m:1", 1),
      () => host.ui.refresh({ surface: "panel", id: "main" } as any),
      () => host.ui.confirm({ title: "", body: "b", ok: "OK" }),
      () => host.ui.confirm({ title: "t".repeat(81), body: "b", ok: "OK" }),
      () => host.ui.confirm({ title: "t", body: "", ok: "OK" }),
      () => host.ui.confirm({ title: "t", body: "é".repeat(2049), ok: "OK" }),
      () => host.ui.confirm({ title: "t", body: "b" } as any),
      () => host.ui.confirm({ title: "t", body: "b", ok: "x".repeat(33) }),
      () => host.ui.confirm({ title: "t", body: "b", ok: "OK", lines: Array.from({ length: 33 }, () => "l") }),
      () => host.ui.confirm({ title: "t", body: "b", ok: "OK", lines: ["x".repeat(201)] }),
      () => host.ui.confirm({ title: "t", body: "b", ok: "OK", colour: "red" } as any),
      () => host.ui.details({ title: "t", body: "b", ok: "OK" } as any),
      () => host.ui.modal.close(1 as any),
      () => host.ui.openUrl(undefined as any),
      () => host.events.subscribe(["no.such.event"]),
      () => host.events.subscribe("app.started" as any),
      () => call(""),
      () => host.net.fetch(""),
    ];
    for (const fn of bad) {
      let promise: Promise<unknown> | undefined;
      assert.doesNotThrow(() => {
        promise = fn();
      });
      await assert.rejects(promise!, (e: unknown) => isHostError(e, "EINVAL"), fn.toString());
    }
    assert.equal(fake.calls.length, 0);
  });

  test("chars limits count Unicode scalar values, not UTF-16 units", async () => {
    fake.respond("ui.confirm", true);
    // 80 emoji are 160 UTF-16 units but 80 chars: allowed.
    assert.equal(await host.ui.confirm({ title: "😀".repeat(80), body: "b", ok: "😀".repeat(32) }), true);
    await assert.rejects(host.ui.confirm({ title: "😀".repeat(81), body: "b", ok: "OK" }), (e: unknown) => isHostError(e, "EINVAL"));
  });

  test("the inline payload rule: fs.write data over 768 KiB encoded is EQUOTA, nothing sent", async () => {
    fake.respond("fs.write", {});
    await host.fs.write("ok.txt", "a".repeat(768 * 1024));
    // 600 KiB of bytes is 800 KiB of base64.
    await assert.rejects(host.fs.write("big.bin", new Uint8Array(600 * 1024)), (e: unknown) => isHostError(e, "EQUOTA"));
    // JSON escaping counts: a quote is two bytes on the wire.
    await assert.rejects(host.fs.write("q.txt", '"'.repeat(400 * 1024)), (e: unknown) => isHostError(e, "EQUOTA"));
    // Non-ASCII counts in UTF-8 bytes.
    await assert.rejects(host.fs.write("u.txt", "é".repeat(400 * 1024)), (e: unknown) => isHostError(e, "EQUOTA"));
    assert.equal(fake.callsTo("fs.write").length, 1);
  });

  test("malformed host results are EINTERNAL", async () => {
    const cases: Array<[string, unknown, () => Promise<unknown>]> = [
      ["fs.read", 42, () => host.fs.read("x")],
      ["fs.read", "not base64 !!", () => host.fs.readBytes("x")],
      ["fs.list", { nope: true }, () => host.fs.list()],
      ["fs.list", [5], () => host.fs.list()],
      ["fs.list", ["bare-name"], () => host.fs.list()],
      ["fs.stat", { type: "file", size: 2 }, () => host.fs.stat("x")],
      ["fs.home.stat", {}, () => host.fs.home.stat("x")],
      ["fs.system.read", 7, () => host.fs.system.read("/proc/cmdline")],
      ["fs.system.stat", { dir: "no" }, () => host.fs.system.stat("/proc/cmdline")],
      ["plugin.asset.read", null, () => host.plugin.asset.read("x")],
      ["steam.gamefiles.read", { data: 1 }, () => host.steam.gamefiles.read(1, "install", "x")],
      ["steam.gamefiles.read", { data: "", encoding: "hex", offset: 0, size: 0 }, () => host.steam.gamefiles.read(1, "install", "x")],
      ["ui.confirm", "yes", () => host.ui.confirm({ title: "t", body: "b", ok: "OK" })],
      ["ui.openUrl", true, () => host.ui.openUrl("https://a.example.com/")],
    ];
    for (const [method, result, fn] of cases) {
      fake.respond(method, result);
      await assert.rejects(fn(), (e: unknown) => isHostError(e, "EINTERNAL"), `${method} ${JSON.stringify(result)}`);
    }
  });

  test("plugin.asset.json rejects with EINVAL for invalid JSON", async () => {
    fake.respond("plugin.asset.read", "{not json");
    await assert.rejects(host.plugin.asset.json("i18n/x.json"), (e: unknown) => isHostError(e, "EINVAL"));
  });

  test("ui.modal.open needs definePlugin()", async () => {
    await assert.rejects(host.ui.modal.open({ surface: "panel", id: "main", inst: 1 }, { type: "panel" }), (e: unknown) => isHostError(e, "EINVAL"));
    assert.equal(fake.calls.length, 0);
  });

  test("outside the runtime every call rejects with ENOTSUP", async () => {
    delete (globalThis as any).__bathys;
    await assert.rejects(host.storage.keys(), (e: unknown) => isHostError(e, "ENOTSUP"));
    await assert.rejects(host.ui.modal.open({ surface: "panel", id: "main", inst: 1 }, { type: "panel" }), (e: unknown) => isHostError(e, "ENOTSUP"));
    assert.equal(runtime.available, false);
    assert.equal(runtime.manifest, undefined);
    assert.equal(runtime.steamLanguage, undefined);
    assert.equal(runtime.api, undefined);
  });

  test("isHostError recognises HostErrors from another SDK copy by shape", () => {
    const foreign = Object.assign(new Error("x"), { name: "HostError", code: "EPERM" });
    assert.ok(isHostError(foreign));
    assert.ok(isHostError(foreign, "EPERM"));
    assert.ok(!isHostError(foreign, "ENET"));
    assert.ok(!isHostError(new Error("plain")));
    assert.ok(!isHostError(null));
  });
});

describe("runtime info and log", () => {
  test("runtime exposes manifest, layers, locale and steamLanguage from the bridge", () => {
    assert.equal(runtime.available, true);
    assert.equal(runtime.bridgeVersion, 1);
    assert.equal(runtime.api, "1.1.0", "the host API version (init.api)");
    assert.equal(runtime.manifest!.id, "io.github.test.sample");
    assert.deepEqual(runtime.layers, { l0: true, l1: true, l2: false, l3: false });
    assert.equal(runtime.locale, "en");
    assert.equal(runtime.steamLanguage, "english");
    fake.steamLanguage = undefined;
    assert.equal(runtime.steamLanguage, undefined);
  });

  test("log.* goes to __bathys.log with the level", () => {
    log.debug("d", 1);
    log.info("i");
    log.warn("w");
    log.error("e", { x: 1 });
    assert.deepEqual(fake.logs, [
      { level: "debug", text: "d 1" },
      { level: "info", text: "i" },
      { level: "warn", text: "w" },
      { level: "error", text: 'e {"x":1}' },
    ]);
  });

  test("a throwing bridge log never throws into plugin code", () => {
    fake.log = () => {
      throw new Error("log sink broke");
    };
    assert.doesNotThrow(() => log.error("x"));
  });
});
