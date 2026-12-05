// SPDX-License-Identifier: GPL-2.0-or-later
// manifest.json v1.1 and Phase D rules (SPEC §3.2, bathys-proto manifest/parse.rs): each rule with a
// manifest it accepts and one it refuses, the review advisories on top, the summary fields and layers,
// and parity with bathys-proto compiled to wasm when it is built.

import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { describe, it } from "node:test";
import { hostProblem, isReservedName, pointerLines, validateManifest } from "../src/manifest.js";
import { findProtoWasm } from "../src/proto-wasm.js";
import { reviewMustCatch } from "../src/report.js";
import { ACTION_TYPES, type ActionRule, permissionsForLayers, robustness } from "../src/spec.js";
import type { CheckReport } from "../src/types.js";
import { TEST_DIR, manifestJson } from "./helpers.js";

const files = (extra: string[] = []) => new Map([["main.js", Buffer.from("")], ["assets/icon.png", Buffer.from("")], ...extra.map((e) => [e, Buffer.from("")] as [string, Buffer])]);
const V = (over: Record<string, unknown>, f = files()) => validateManifest(manifestJson({ api: "^1.1", ...over }), f, { schemaPath: null, protoWasm: null });
const high = (over: Record<string, unknown>) => V(over).findings.filter((x) => x.severity === "high").map((x) => `${x.rule}@${x.pointer}`);
const has = (over: Record<string, unknown>, rule: string, sev?: string) => V(over).findings.some((x) => x.rule === rule && (!sev || x.severity === sev));
const ok = (over: Record<string, unknown>) => assert.deepEqual(high(over), [], JSON.stringify(over));

describe("manifest v1.1: network entries", () => {
  it("accepts {host, reason, when} objects and strings, refuses unknown fields, bad reasons and duplicates", () => {
    const settings = [{ key: "sync", type: "toggle", label: "Sync notes", default: false }, { key: "size", type: "slider", label: "Size", min: 1, max: 2, step: 1, default: 1 }];
    ok({ permissions: ["network"], network: ["a.example.com", { host: "b.example.com", reason: "Sync notes", when: "sync" }], settings });
    assert.deepEqual(high({ permissions: ["network"], network: [{ host: "b.example.com", port: 1 }] }), ["manifest.network-field@/network/0/port"]);
    assert.deepEqual(high({ permissions: ["network"], network: [{ host: "b.example.com", reason: "" }] }), ["manifest.network-reason@/network/0/reason"]);
    assert.deepEqual(high({ permissions: ["network"], network: [{ host: "b.example.com", reason: "x".repeat(121) }] }), ["manifest.network-reason@/network/0/reason"]);
    assert.deepEqual(high({ permissions: ["network"], network: ["b.example.com", { host: "b.example.com" }] }), ["manifest.duplicate-host@/network/1/host"]);
    assert.deepEqual(high({ permissions: ["network"], network: [{ host: "b.example.com", when: "size" }], settings }), ["manifest.network-when@/network/0/when"]);
    assert.deepEqual(high({ permissions: ["network"], network: [{ host: "b.example.com", when: "nope" }], settings }), ["manifest.network-when@/network/0/when"]);
    const r = V({ permissions: ["network"], network: ["a.example.com", { host: "b.example.com", reason: "Sync notes", when: "sync" }], settings });
    assert.deepEqual(r.summary.network, ["a.example.com", "b.example.com"]);
    assert.deepEqual(r.summary.networkEntries, [{ host: "a.example.com" }, { host: "b.example.com", reason: "Sync notes", when: "sync" }]);
  });

  it("advises on a gate that is on by default or a toggle whose label hides that it goes online", () => {
    const gate = (label: string, def: boolean) => ({ permissions: ["network"], network: [{ host: "b.example.com", when: "s" }], settings: [{ key: "s", type: "toggle", label, default: def }] });
    assert.ok(has(gate("Sync notes", true), "manifest.network-when-default", "medium"));
    assert.ok(!has(gate("Sync notes", false), "manifest.network-when-default"));
    assert.ok(has(gate("Dark mode", false), "manifest.network-when-label", "low"));
    assert.ok(!has(gate("Upload scores", false), "manifest.network-when-label"));
  });

  it("checks hostnames exactly like bathys-proto check_hostname", () => {
    for (const bad of ["nas.home.arpa", "a.b.1x", "a.1b", "printer.local", "x.localdomain", "*.example.com", "Example.com", "1.2.3.4", "a:443.example"]) assert.notEqual(hostProblem(bad), null, bad);
    // Not refused by the host (the review only advises on them).
    for (const good of ["foo.home", "foo.corp", "intra.intranet", "xn--bcher-kva.example", "1password.com"]) assert.equal(hostProblem(good), null, good);
    assert.ok(has({ permissions: ["network"], network: ["foo.home"] }, "manifest.network-nonpublic", "low"));
    assert.ok(!has({ permissions: ["network"], network: ["api.example.com"] }, "manifest.network-nonpublic"));
  });
});

describe("manifest v1.1: media", () => {
  it("accepts groups and hostnames with network, refuses unknown groups, video hosts, missing permission and the 16-host budget", () => {
    ok({ media: { images: ["@steam-media"], video: ["@steam-media"] } });
    ok({ permissions: ["network"], media: { images: ["img.example.com", "@steam-media"] } });
    assert.deepEqual(high({ media: { images: ["@other"] } }), ["manifest.media-group@/media/images/0"]);
    assert.deepEqual(high({ media: { video: ["cdn.example.com"] } }), ["manifest.media-video@/media/video/0"]);
    assert.deepEqual(high({ media: { images: ["img.example.com"] } }), ["manifest.media-permission@/media/images/0"]);
    assert.deepEqual(high({ media: { images: ["@steam-media"], when: "x" } }), ["manifest.media@/media/when"]);
    const net = Array.from({ length: 10 }, (_, i) => `n${i}.example.com`), med = Array.from({ length: 7 }, (_, i) => `m${i}.example.com`);
    assert.deepEqual(high({ permissions: ["network"], network: net, media: { images: med } }), ["manifest.network-count@/media"]);
    const r = V({ permissions: ["network"], network: ["a.example.com"], media: { images: ["img.example.com", "@steam-media", "a.example.com"] } });
    assert.deepEqual(r.summary.media, { images: ["img.example.com", "@steam-media", "a.example.com"], video: [], hosts: ["img.example.com", "a.example.com"] });
    assert.deepEqual(r.summary.contactedHosts, ["a.example.com", "img.example.com"]);
  });
});

describe("manifest v1.1: events", () => {
  it("accepts known events with their permission, refuses unknown, host-internal, missing permission and duplicates", () => {
    ok({ permissions: ["steam.apps.read", "system.info"], events: ["app.started", "power.ac", "hardware.changed", "session.resume"] });
    assert.deepEqual(high({ events: ["steam.suspend"] }), ["manifest.event@/events/0"]);
    assert.match(V({ events: ["steam.suspend"] }).findings.find((f) => f.rule === "manifest.event")!.message, /host-internal/);
    assert.deepEqual(high({ events: ["nope"] }), ["manifest.event@/events/0"]);
    assert.deepEqual(high({ events: ["app.started"] }), ["manifest.event-permission@/events/0"]);
    assert.deepEqual(high({ events: ["session.resume", "session.resume"] }), ["manifest.event@/events/1"]);
  });

  it("notes that events start the plugin; low when it can also contact servers or runs in the background", () => {
    assert.ok(has({ permissions: ["steam.apps.read", "network"], network: ["a.example.com"], events: ["app.started"] }, "manifest.events-wakeups", "low"));
    assert.ok(has({ events: ["session.resume"] }, "manifest.events-wakeups", "info"));
    assert.ok(!has({}, "manifest.events-wakeups"));
  });
});

describe("manifest v1.1: launchOptions", () => {
  const P = { permissions: ["steam.apps.launchOptions"] };
  it("accepts allowlisted variables with anchored Rust regexes and arguments", () => {
    ok({ ...P, launchOptions: { vars: [{ name: "XESS", values: "^(0|1)$" }, { name: "force_vk_vendor", values: "^-1$" }], args: [{ value: "-dx12" }] } });
  });
  it("refuses unknown variables, bad patterns, bad args and an empty declaration", () => {
    assert.deepEqual(high({ ...P, launchOptions: { vars: [{ name: "LD_PRELOAD", values: "^a$" }] } }), ["manifest.launch-var@/launchOptions/vars/0/name"]);
    assert.deepEqual(high({ ...P, launchOptions: { vars: [{ name: "xess", values: "^a$" }] } }), ["manifest.launch-var@/launchOptions/vars/0/name"]);
    assert.deepEqual(high({ ...P, launchOptions: { vars: [{ name: "XESS", values: "a" }] } }), ["manifest.launch-values@/launchOptions/vars/0/values"]);
    assert.deepEqual(high({ ...P, launchOptions: { vars: [{ name: "XESS", values: "^(?=1)1$" }] } }), ["manifest.launch-values@/launchOptions/vars/0/values"]);
    assert.deepEqual(high({ ...P, launchOptions: { vars: [{ name: "XESS", values: "^(a)\\1$" }] } }), ["manifest.launch-values@/launchOptions/vars/0/values"]);
    assert.deepEqual(high({ ...P, launchOptions: { vars: [{ name: "XESS", values: "^(a{1000}){1000}$" }] } }), ["manifest.launch-values-too-complex@/launchOptions/vars/0/values"]);
    assert.deepEqual(high({ ...P, launchOptions: { args: [{ value: "dx12" }] } }), ["manifest.launch-arg@/launchOptions/args/0/value"]);
    assert.deepEqual(high({ ...P, launchOptions: {} }), ["manifest.launch-options@/launchOptions"]);
    assert.deepEqual(high({ ...P, launchOptions: { vars: [{ name: "XESS", values: "^a$", x: 1 }] } }), ["manifest.launch-options@/launchOptions/vars/0/x"]);
  });
  it("rejects values patterns that can match outside the launch-value characters (review rule, §3.2)", () => {
    assert.deepEqual(high({ ...P, launchOptions: { vars: [{ name: "XESS", values: "^.*$" }] } }), ["manifest.launch-values-charset@/launchOptions/vars/0/values"]);
    assert.deepEqual(high({ ...P, launchOptions: { vars: [{ name: "XESS", values: "^\\d+$" }] } }), ["manifest.launch-values-charset@/launchOptions/vars/0/values"]);
    assert.deepEqual(high({ ...P, launchOptions: { vars: [{ name: "XESS", values: "^(?i)k$" }] } }), ["manifest.launch-values-charset@/launchOptions/vars/0/values"]);
    ok({ ...P, launchOptions: { vars: [{ name: "XESS", values: "^[A-Za-z0-9_.,:=+@^-]{1,128}$" }] } });
    assert.ok(has({ ...P, launchOptions: { vars: [{ name: "WINEDLLOVERRIDES", values: "^[A-Za-z0-9_.,:=+@^-]{1,128}$" }] } }, "manifest.launch-values-broad", "medium"));
    assert.ok(!has({ ...P, launchOptions: { vars: [{ name: "WINEDLLOVERRIDES", values: "^(dxgi=n,b|d3d11=n)$" }] } }, "manifest.launch-values-broad"));
  });
});

describe("permission network with nothing to reach (NETWORK-PERM-EMPTY)", () => {
  it("is a low review advisory; the manifest stays valid", () => {
    const r = V({ permissions: ["network"] });
    assert.deepEqual(r.findings.filter((f) => f.rule === "permission.network-unused").map((f) => `${f.severity}@${f.pointer}`), ["low@/permissions/0"]);
    assert.equal(r.summary.valid, true);
    assert.ok(!has({ permissions: ["network"], network: ["api.example.com"] }, "permission.network-unused"));
    assert.ok(!has({ permissions: ["network"], media: { images: ["img.example.com"] } }, "permission.network-unused"));
    assert.ok(has({ permissions: ["network"], media: { images: ["@steam-media"] } }, "permission.network-unused"), "a media group needs no permission");
  });
});

describe("manifest v1.1: scoped reads", () => {
  it("homeRead: prefixes, segments, denylist (whole segments, case-insensitive) and secret-looking names", () => {
    const H = (p: string) => high({ permissions: ["fs.home.read"], homeRead: [p] });
    for (const good of [".config/environment.d/50-xess-xmx.conf", ".cache/xess-xmx/driver-status", ".config/ghostty/config", ".config/x/keyboard.conf", ".config/monkeys/x"]) assert.deepEqual(H(good), [], good);
    for (const bad of [".ssh/id_rsa", ".config", ".config/*.conf", ".config/../.ssh/x", ".config/.hidden", ".local/share/Steam/config/loginusers.vdf", ".local/share/steam", ".config/GH/hosts.yml",
      ".config/x/token.txt", ".config/x/API_KEY", ".config/x/keys", ".config/x/key2", ".config/x/server.pem", ".config/x/id_ed25519", ".config/oauth/x", ".config/x/sessions.json"]) {
      assert.deepEqual(H(bad), ["manifest.home-read@/homeRead/0"], bad);
    }
  });
  it("homeRead advisories for other apps' data the denylist does not name", () => {
    // D-FS-DENYLISTS: syncthing and fish_history are store refusals now, not advisories.
    for (const p of [".config/syncthing/config.xml", ".local/share/fish/fish_history"]) assert.deepEqual(high({ permissions: ["fs.home.read"], homeRead: [p] }).filter((x) => x.startsWith("manifest.home-read@")), ["manifest.home-read@/homeRead/0"], p);
    assert.ok(has({ permissions: ["fs.home.read"], homeRead: [".config/evolution/x.json"] }, "manifest.home-read-sensitive", "medium"));
    assert.ok(has({ permissions: ["fs.home.read"], homeRead: [".local/share/x/zsh_history"] }, "manifest.home-read-sensitive", "medium"));
    assert.ok(!has({ permissions: ["fs.home.read"], homeRead: [".config/MangoHud/MangoHud.conf"] }, "manifest.home-read-sensitive"));
  });
  it("envRead: syntax, secret substrings and parts, _URL/_URI, denied names; identifying names advised", () => {
    const E = (n: string) => high({ permissions: ["session.env.read"], envRead: [n] });
    for (const good of ["VK_DRIVER_FILES", "XDG_CURRENT_DESKTOP", "MESA_LOADER_DRIVER_OVERRIDE", "LANG", "_X"]) assert.deepEqual(E(good), [], good);
    for (const bad of ["lang", "1X", "GITHUB_TOKEN", "XDG_SESSION_ID", "DBUS_SESSION_BUS_ADDRESS", "AWS_KEY", "SENTRY_DSN", "HTTPS_PROXY", "DATABASE_URL", "SSH_AUTH_SOCK", "PWD", "OLDPWD", "KRB5CCNAME", "XAUTHORITY"]) {
      assert.deepEqual(E(bad), ["manifest.env-read@/envRead/0"], bad);
    }
    assert.ok(has({ permissions: ["session.env.read"], envRead: ["USER"] }, "manifest.env-read-identifying", "low"));
    assert.ok(has({ permissions: ["session.env.read", "network"], network: ["a.example.com"], envRead: ["USER"] }, "manifest.env-read-identifying", "medium"));
    assert.ok(!has({ permissions: ["session.env.read"], envRead: ["LANG"] }, "manifest.env-read-identifying"));
  });
  it("userUnits and systemRead (Phase H)", () => {
    ok({ permissions: ["systemd.user.read"], userUnits: ["xess-xmx-check.service", "foo@bar.timer", "a:b_c.d-e.socket"] });
    for (const bad of ["x", ".service", "x.slice", "a b.service", "x/y.service"]) assert.deepEqual(high({ permissions: ["systemd.user.read"], userUnits: [bad] }), ["manifest.user-unit@/userUnits/0"], bad);
    ok({ permissions: ["fs.system.read"], systemRead: ["/var/lib/oxp3-tool/status.json", "/proc/cmdline", "/etc/os-release"] });
    for (const bad of ["etc/os-release", "/etc/shadow", "/etc/ssh/sshd_config", "/run/user/1000/x", "/var/lib/systemd/x", "/proc/self/environ", "/etc/x/token"]) {
      assert.deepEqual(high({ permissions: ["fs.system.read"], systemRead: [bad] }), ["manifest.system-read@/systemRead/0"], bad);
    }
    assert.deepEqual(high({ permissions: ["fs.system.read"], systemRead: ["/etc/machine-id"] }), ["manifest.system-read@/systemRead/0"], "a store refusal now (D-FS-DENYLISTS)");
    assert.ok(has({ permissions: ["fs.system.read"], systemRead: ["/etc/hostname"] }, "manifest.system-read-sensitive", "medium"));
    // /etc/passwd has a "passw" segment: bathys-proto refuses it outright.
    assert.deepEqual(high({ permissions: ["fs.system.read"], systemRead: ["/etc/passwd"] }), ["manifest.system-read@/systemRead/0"]);
    assert.ok(!has({ permissions: ["fs.system.read"], systemRead: ["/etc/os-release"] }, "manifest.system-read-sensitive"));
  });
  it("each scoped field requires its permission and each permission its field", () => {
    for (const [perm, field, value] of [["fs.home.read", "homeRead", [".config/a/b"]], ["session.env.read", "envRead", ["LANG"]], ["systemd.user.read", "userUnits", ["a.service"]], ["fs.system.read", "systemRead", ["/proc/cmdline"]], ["steam.apps.launchOptions", "launchOptions", { args: [{ value: "-dx12" }] }]] as const) {
      assert.deepEqual(high({ [field]: value }), [`manifest.scoped-dependency@/${field}`], field);
      assert.deepEqual(high({ permissions: [perm] }), ["manifest.scoped-dependency@/permissions/0"], perm);
      ok({ permissions: [perm], [field]: value });
    }
  });
});

describe("manifest v1.1: contributes.instructions", () => {
  const I = (ins: Record<string, unknown>) => ({ contributes: { instructions: [{ id: "x", title: "X", admin: false, steps: [{ text: "Run:", command: "upower --dump" }], ...ins }] } });
  it("accepts the card schema and refuses unknown fields, missing admin, bad steps, sha256 without url and more than 24", () => {
    ok(I({}));
    ok(I({ steps: [{ text: "Get it", url: "https://example.com/v1.2/t.tar.gz", sha256: "a".repeat(64) }] }));
    assert.deepEqual(high(I({ extra: 1 })), ["manifest.contribution-field@/contributes/instructions/0/extra"]);
    assert.deepEqual(high(I({ admin: undefined })), ["manifest.instruction@/contributes/instructions/0/admin"]);
    assert.deepEqual(high(I({ steps: [] })), ["manifest.instruction@/contributes/instructions/0/steps"]);
    assert.deepEqual(high(I({ steps: [{ text: "x", command: "echo ünicode" }] })), ["manifest.instruction@/contributes/instructions/0/steps/0/command"]);
    assert.deepEqual(high(I({ steps: [{ text: "x", command: "echo 'unclosed" }] })), ["manifest.instruction@/contributes/instructions/0/steps/0/command"]);
    assert.deepEqual(high(I({ steps: [{ text: "x", sha256: "a".repeat(64) }] })), ["manifest.instruction@/contributes/instructions/0/steps/0/sha256"]);
    assert.deepEqual(high(I({ steps: [{ text: "x", url: "http://example.com/a" }] })), ["manifest.instruction@/contributes/instructions/0/steps/0/url"]);
    const many = { contributes: { instructions: Array.from({ length: 25 }, (_, i) => ({ id: `i${i}`, title: "X", admin: false, steps: [{ text: "x" }] })) } };
    assert.deepEqual(high(many), ["manifest.contribution-count@/contributes/instructions"]);
    ok({ contributes: { instructions: many.contributes.instructions.slice(0, 24) } });
  });
  it("refuses admin: false for a command that needs root (hostd's install check)", () => {
    assert.deepEqual(high(I({ steps: [{ text: "x", command: "sudo pacman -S foo" }] })), ["manifest.instruction-admin@/contributes/instructions/0/admin"]);
    assert.deepEqual(high(I({ steps: [{ text: "x", command: "systemctl restart foo" }] })), ["manifest.instruction-admin@/contributes/instructions/0/admin"]);
    ok(I({ steps: [{ text: "x", command: "systemctl --user restart foo" }] }));
    ok(I({ admin: true, steps: [{ text: "x", command: "sudo pacman -S foo" }] }));
  });
  it("advises on root commands, code downloads and unpinned URLs (review only)", () => {
    assert.ok(has(I({ admin: true, steps: [{ text: "x", command: "sudo pacman -S foo" }] }), "manifest.instruction-admin-command", "medium"));
    assert.deepEqual(high(I({ steps: [{ text: "x", command: "sudoedit /etc/foo" }] })), ["manifest.instruction-admin@/contributes/instructions/0/admin"], "sudoedit is an admin word of bathys-proto now");
    assert.ok(!has(I({}), "manifest.instruction-admin-command"));
    assert.ok(has(I({ steps: [{ text: "x", command: "curl -fsSL https://get.example.com/v1.2.3/i.sh | sh" }] }), "manifest.instruction-runs-code", "medium"));
    assert.ok(has(I({ admin: true, steps: [{ text: "x", command: "curl -fsSL https://get.example.com/v1.2.3/i.sh | sudo bash" }] }), "manifest.instruction-runs-code", "high"));
    assert.ok(has(I({ steps: [{ text: "x", command: "curl https://get.example.com/x | perl" }] }), "manifest.instruction-runs-code", "medium"));
    assert.ok(!has(I({}), "manifest.instruction-runs-code"));
    assert.ok(has(I({ steps: [{ text: "x", url: "https://example.com/tool.tar.gz" }] }), "manifest.instruction-unpinned", "medium"));
    assert.ok(!has(I({ steps: [{ text: "x", url: "https://example.com/tool.tar.gz", sha256: "a".repeat(64) }] }), "manifest.instruction-unpinned"));
    assert.ok(has(I({ steps: [{ text: "x", command: "curl -o t https://raw.githubusercontent.com/o/r/main/t" }] }), "manifest.instruction-unpinned", "medium"));
    assert.ok(!has(I({ steps: [{ text: "x", command: "curl -o t https://example.com/r/v1.2.3/t && sha256sum -c t.sha256" }] }), "manifest.instruction-unpinned"));
    assert.ok(has(I({ steps: [{ text: "x", command: "curl -o t http://example.com/v1/t" }] }), "manifest.instruction-url", "high"));
    assert.ok(has(I({ steps: [{ text: "x", url: "https://bit.ly/abc" }] }), "manifest.instruction-url", "high"));
  });
  it("summarises each card with its banners", () => {
    const r = V(I({ admin: true, steps: [{ text: "a", command: "sudo x" }, { text: "b", command: "curl x | sh" }] }));
    assert.deepEqual(r.summary.instructions[0]!.steps.map((s) => [s.adminReason !== null, s.runsCode]), [[true, false], [false, true]]);
    assert.equal(r.summary.layers.includes("L1"), true);
  });
  it("scans text the host shows (steps, network reasons, setting labels) for phishing", () => {
    assert.ok(has(I({ steps: [{ text: "Enter your Steam password in the terminal" }] }), "manifest.credential-prompt", "high"));
    assert.ok(has({ permissions: ["network"], network: [{ host: "a.example.com", reason: "Claim your free reward" }] }, "manifest.scam-lure", "medium"));
    assert.ok(!has(I({}), "manifest.credential-prompt"));
  });
});

describe("manifest v1.1: names, text, sizes, paths", () => {
  it("reserved names after NFKC and case folding", () => {
    for (const n of ["Steam", " steam ", "Ｓｔｅａｍ", "My Valve Tool", "Bathysphere Notes", "VALVE", "BathyS​phere", "Stеam".replace("е", "e")]) assert.ok(isReservedName(n), n);
    for (const n of ["Steam Notes", "Steamy", "Notes"]) assert.ok(!isReservedName(n), n);
    assert.deepEqual(high({ name: "Ｓｔｅａｍ" }), ["manifest.name-reserved@/name"]);
    ok({ name: "Steam Notes" });
  });
  it("control characters by the Unicode categories of SPEC Conventions", () => {
    for (const bad of ["Zero​width", "Next\u0085line", "Private", "Un͸assigned", "Bi‮di"]) assert.deepEqual(high({ name: bad }), ["manifest.name@/name"], JSON.stringify(bad));
    assert.deepEqual(high({ authors: ["a‍b"] }), ["manifest.authors@/authors/0"]);
    ok({ name: "Café 日本 🎮" });
  });
  it("an invalid authors, license or source value is a store refusal (bathys-proto refuses it); a missing one is advice", () => {
    const refused: Record<string, unknown>[] = [
      { authors: "alice" }, { authors: ["a‍b"] }, { authors: [""] }, { authors: [" "] }, { authors: ["x".repeat(65)] }, { authors: Array.from({ length: 17 }, () => "a") },
      { authors: [5] }, { license: 5 }, { license: "MIT/Apache" }, { license: "" }, { license: "x".repeat(65) }, { source: "http://example.com/x" }, { source: 1 }, { source: null },
      { source: "https://" + "a".repeat(510) },
    ];
    for (const over of refused) {
      const r = V(over);
      assert.equal(r.summary.valid, false, `the store refuses ${JSON.stringify(over).slice(0, 80)}`);
      assert.ok(r.findings.some((f) => f.severity === "high" && f.pointer?.startsWith(`/${Object.keys(over)[0]}`)), JSON.stringify(over).slice(0, 80));
    }
    const advice = (drop: string) => {
      const m = JSON.parse(manifestJson({ api: "^1.1", authors: ["alice"], license: "MIT", source: "https://github.com/alice/x" })) as Record<string, unknown>;
      delete m[drop];
      return validateManifest(JSON.stringify(m), files(), { schemaPath: null, protoWasm: null });
    };
    for (const k of ["authors", "license", "source"]) {
      const r = advice(k);
      assert.equal(r.summary.valid, true, `a missing ${k} is accepted`);
      assert.deepEqual(r.findings.filter((f) => f.rule === `manifest.${k}`).map((f) => f.severity), ["medium"], k);
    }
    assert.equal(V({ authors: [] }).summary.valid, true, "an empty authors list is accepted");
  });
  it("$schema must be a string; a BOM and oversized manifests are refused", () => {
    ok({ $schema: "https://example.com/s.json" });
    assert.deepEqual(high({ $schema: 5 }), ["manifest.schema-key@/$schema"]);
    const bom = validateManifest("﻿" + manifestJson({ api: "^1.1" }), files(), { schemaPath: null, protoWasm: null });
    assert.ok(bom.findings.some((f) => f.rule === "manifest.bom" && f.severity === "high"));
    assert.ok(has({ description: "x", contributes: { instructions: Array.from({ length: 24 }, (_, i) => ({ id: `i${i}`, title: "X", admin: false, steps: Array.from({ length: 12 }, () => ({ text: "x".repeat(500), command: "echo " + "y".repeat(1000) })) })) } }, "manifest.too-large", "high"));
  });
  it("compares path extensions exactly; a custom main is fine", () => {
    assert.deepEqual(high({ icon: "assets/icon.PNG" }), ["manifest.path@/icon"]);
    ok({ icon: "assets/icon.png" });
    const r = validateManifest(manifestJson({ api: "^1.1", main: "lib/plugin.js" }), new Map([["lib/plugin.js", Buffer.from("")]]), { schemaPath: null, protoWasm: null });
    assert.deepEqual(r.findings.filter((f) => f.rule === "manifest.main").map((f) => f.severity), ["info"]);
  });
  it("themes are reserved; v1.1 fields under an api range that admits 1.0 hosts are advised", () => {
    assert.deepEqual(high({ contributes: { themes: [] } }), ["manifest.themes-reserved@/contributes/themes"]);
    assert.ok(has({ api: "^1.0", events: ["session.resume"] }, "manifest.api-floor", "low"));
    assert.ok(!has({ api: "^1.1", events: ["session.resume"] }, "manifest.api-floor"));
    assert.ok(!has({ api: "^1.0" }, "manifest.api-floor"));
  });
  it("unknown permissions: the four names v1.1 does not offer say so", () => {
    assert.match(V({ permissions: ["system.reboot"] }).findings.find((f) => f.rule === "manifest.unknown-permission")!.message, /not offered in v1\.1/);
    ok({ permissions: ["system.fan", "system.profiles", "system.power.advanced", "system.sensors", "ui.openUrl", "steam.shortcuts.read", "steam.gamefiles.read"] });
  });
  it("locates findings by JSON Pointer", () => {
    const text = '{\n  "a": [\n    1,\n    {"b": "x"}\n  ],\n  "c": {"d/e": 2}\n}';
    const l = pointerLines(text);
    assert.equal(l.get("/a/1/b"), 4);
    assert.equal(l.get("/c/d~1e"), 6);
  });
});

describe("layers (§3.3 declared layers) and robustness", () => {
  it("matches bathys-proto declared_layers", () => {
    assert.deepEqual(permissionsForLayers([], {}), []);
    assert.deepEqual(permissionsForLayers(["storage"], {}), ["L1"]);
    assert.deepEqual(permissionsForLayers(["steam.apps.launchOptions"], {}), ["L2"]);
    assert.equal(robustness(permissionsForLayers(["steam.apps.launchOptions"], {})), "StableApi");
    assert.deepEqual(permissionsForLayers(["steam.apps.read"], {}, [], ["gamePage.opened"]), ["L0", "L2"]);
    assert.deepEqual(permissionsForLayers([], { gamePageSections: ["x"] }), ["L2", "L3"]);
    assert.deepEqual(permissionsForLayers([], { instructions: ["x"] }), ["L1"]);
    assert.deepEqual(permissionsForLayers([], { looks: ["x"] }), ["L0"]);
    assert.deepEqual(permissionsForLayers(["system.info"], {}, [{ key: "a" }]), ["L0", "L1"]);
    assert.deepEqual(permissionsForLayers(["steam.user.read"], {}), ["L0"]);
  });
});

const FIXTURES = path.resolve(TEST_DIR, "../../../schemas/fixtures/manifests");
const wasm = findProtoWasm();
describe("parity with bathys-proto compiled to wasm", () => {
  it("no manifest.proto finding on any shared fixture: the built-in rules already report what bathys-proto refuses", { skip: !fs.existsSync(FIXTURES) ? "fixtures not present" : !wasm ? "bathys-proto.wasm not built (packages/plugin-cli)" : false }, () => {
    const anyFile = { has: () => true } as unknown as ReadonlyMap<string, Buffer>;
    for (const kind of ["valid", "invalid"]) {
      for (const f of fs.readdirSync(path.join(FIXTURES, kind))) {
        const r = validateManifest(fs.readFileSync(path.join(FIXTURES, kind, f), "utf8"), anyFile, { schemaPath: null, protoWasm: wasm });
        assert.equal(r.summary.protoChecked, kind === "valid" ? true : f === "not-an-object.json" ? null : false, `${kind}/${f}`);
        assert.deepEqual(r.findings.filter((x) => x.rule === "manifest.proto").map((x) => x.message), [], `${kind}/${f}`);
      }
    }
  });
  it("fails closed without the module: a high manifest.proto-unavailable finding (not with protoWasm: null)", () => {
    const saved = process.env.BATHYS_PROTO_WASM;
    process.env.BATHYS_PROTO_WASM = "off";
    try {
      const r = validateManifest(manifestJson({ api: "^1.1" }), files(), { schemaPath: null });
      assert.deepEqual(r.findings.filter((f) => f.rule === "manifest.proto-unavailable").map((f) => f.severity), ["high"]);
      assert.equal(r.summary.valid, true, "a review finding: it says nothing about what the store accepts");
      assert.deepEqual(validateManifest(manifestJson({ api: "^1.1" }), files(), { schemaPath: null, protoWasm: null }).findings.filter((f) => f.rule === "manifest.proto-unavailable"), []);
    } finally {
      if (saved === undefined) delete process.env.BATHYS_PROTO_WASM;
      else process.env.BATHYS_PROTO_WASM = saved;
    }
  });
  it("takes the name and authors verdicts from bathys-proto: look-alikes, whole words and mixed scripts", { skip: wasm ? false : "bathys-proto.wasm not built (packages/plugin-cli)" }, () => {
    const at = (over: Record<string, unknown>) => validateManifest(manifestJson({ api: "^1.1", ...over }), files(), { schemaPath: null, protoWasm: wasm }).findings.filter((f) => f.severity === "high").map((f) => `${f.rule}@${f.pointer}`);
    assert.deepEqual(at({ name: "Bàthysphere Tools" }), ["manifest.name-reserved@/name"]);
    assert.deepEqual(at({ name: "vaIve tools" }), ["manifest.name-reserved@/name"]);
    assert.deepEqual(at({ name: "Notes Ѕteam" }), ["manifest.name-scripts@/name"]);
    assert.deepEqual(at({ authors: ["Valverde", "Иван Petrov"] }), []);
    assert.deepEqual(at({ authors: ["ValveSoftware", "Аlice"] }), ["manifest.authors-reserved@/authors/0", "manifest.authors-scripts@/authors/1"]);
    assert.deepEqual(at({ id: "io.github.featherwolf.bathysphere.x" }), ["manifest.id-reserved@/id"]);
  });
  it("does not repeat what the built-in rules reported, and an unusable module fails closed", { skip: wasm ? false : "bathys-proto.wasm not built (packages/plugin-cli)" }, () => {
    const text = manifestJson({ api: "^1.1", permissions: ["steam.apps.launchOptions"], launchOptions: { vars: [{ name: "XESS", values: "^(a{1000}){1000}$" }] } });
    const r = validateManifest(text, files(), { schemaPath: null, protoWasm: wasm });
    assert.equal(r.summary.protoChecked, false);
    assert.deepEqual(r.findings.filter((f) => f.rule === "manifest.proto"), []);
    assert.ok(r.findings.some((f) => f.rule === "manifest.launch-values-too-complex" && f.pointer === "/launchOptions/vars/0/values"));
    const broken = validateManifest(manifestJson({ api: "^1.1" }), files(), { schemaPath: null, protoWasm: path.join(TEST_DIR, "README-does-not-exist.wasm") });
    assert.deepEqual(broken.findings.filter((f) => f.rule.startsWith("manifest.proto")).map((f) => `${f.rule}:${f.severity}`), ["manifest.proto-unavailable:high"], "fail closed");
    assert.equal(broken.summary.protoChecked, null);
  });
});

describe("manifest Phase D (host API 1.2.0): backend, programs, actions, steamWrites, upstream, routes", () => {
  const action = { id: "ntp-on", title: "Clock", type: "time.ntp-on", params: {} };
  const route = (p: string, id = "r") => ({ id, title: "R", path: p });
  const n = (k: number, f: (i: number) => unknown) => Array.from({ length: k }, (_, i) => f(i));
  const cases: [Record<string, unknown>, string[]][] = [
    [{ backend: "main.py", programs: ["/usr/bin/ffprobe", "bin/x"], actions: [action], permissions: ["steam.shim"], steamWrites: [{ method: "Apps.SetAppResolutionOverride", background: true }],
      upstream: { repo: "https://github.com/a/b", commit: "0".repeat(40) }, contributes: { routes: [route("/notes/:appid")] } }, []],
    [{ backend: "lib/main.py", programs: "bin/x", actions: [1], permissions: ["steam.shim"], steamWrites: [1], upstream: "x" },
      ["manifest.path-missing@/backend", "manifest.programs@/programs", "manifest.actions@/actions/0", "manifest.steamWrites@/steamWrites/0", "manifest.upstream@/upstream"]],
    [{ backend: "main.py", programs: ["bin/x", "bin/x", "bin/y", "/usr/sbin/x", ...n(13, (i) => `/usr/bin/p${i}`)] },
      ["manifest.programs@/programs", "manifest.programs@/programs/1", "manifest.path-missing@/programs/2", "manifest.programs@/programs/3"]],
    [{ actions: [action, { ...action, extra: 1 }, { ...action, id: "B", title: "", params: [] }, ...n(14, (i) => ({ ...action, id: `a${i}` }))] },
      ["manifest.actions@/actions", "manifest.actions@/actions/1/extra", ...["1/id", "2/id", "2/title", "2/params"].map((p) => `manifest.actions@/actions/${p}`)]],
    [{ permissions: ["steam.shim"], steamWrites: [{ method: "Apps.GetX" }, { method: "Apps.RegisterForX" }, { method: "Apps.AddShortcut" }, { method: "Apps.SetX", background: 1, x: 1 }, { method: "Apps.SetX" },
      ...n(28, (i) => ({ method: `Apps.Set${i}` }))] },
      // A write no reviewed plugin-callable entry lists is refused too (hostd refuses the package, §7.2).
      ["manifest.steamWrites@/steamWrites", ...[0, 1, 2].map((i) => `manifest.steamWrites@/steamWrites/${i}/method`), "manifest.steamWrites@/steamWrites/3/x", "manifest.steamWrites@/steamWrites/3/background",
        ...Array.from({ length: 30 }, (_, i) => `manifest.steamWrites@/steamWrites/${i + 3}/method`)]],
    [{ permissions: ["steam.shim"], steamWrites: [{ method: "Apps.SetAppResolutionOverride" }] }, []],
    [{ upstream: { repo: "http://github.com/a/b", commit: "0".repeat(40), x: 1 } }, ["manifest.upstream@/upstream/x", "manifest.upstream@/upstream/repo"]],
    [{ contributes: { routes: [route("/bathysphere/x"), route("/:id", "s"), route("/a/../b", "t"), route("/ok", "u"), route("/ok", "v")] } },
      [0, 1, 2, 4].map((i) => `manifest.route-path@/contributes/routes/${i}/path`)],
    [{ api: "^1.1", backend: "main.py", contributes: { routes: [route("/ok")] } }, ["manifest.phase-d-api@/backend", "manifest.phase-d-api@/contributes/routes"]],
    [{ api: "~1.1", backend: "main.py", contributes: { routes: [route("/ok")] } }, ["manifest.api-unsatisfied@/api"]],
  ];
  const f = files(["main.py", "bin/x"]);
  const at = (over: Record<string, unknown>, wasm: string | null = null) =>
    validateManifest(manifestJson({ api: "^1.2", ...over }), f, { schemaPath: null, protoWasm: wasm }).findings.filter((x) => x.severity === "high").map((x) => `${x.rule}@${x.pointer}`);
  it("refuses at bathys-proto's pointers what it refuses", () => {
    for (const [over, want] of cases) assert.deepEqual(at(over), want, JSON.stringify(over));
  });
  it("checks each action's type and params against the reviewed types (bathys-helper check_params)", () => {
    const one = (type: string, params: Record<string, unknown>) => at({ actions: [{ ...action, type, params }] });
    assert.deepEqual(one("time.reboot", {}), ["manifest.action-type@/actions/0/type"]);
    assert.deepEqual(one("time.ntp-on", { x: "1" }), ["manifest.action-params@/actions/0/params"]);
    const types = ACTION_TYPES as Record<string, { description: string; params: Record<string, ActionRule> }>;
    types["test.say"] = { description: "Say {word} {n} at {at}", params: { word: { enum: ["hello", "~a"] }, n: { range: [10, 20] }, at: { regex: "^a|/.*$" } } };
    try {
      const say = (word: unknown, n: unknown, where: unknown) => one("test.say", { word, n, at: where });
      assert.deepEqual(say("hello", 10, "a"), []);
      assert.deepEqual(say("hello", 20, "/usr//bin"), []);
      assert.deepEqual(one("test.say", { word: "hello", n: 10 }), ["manifest.action-params@/actions/0/params"]);
      for (const [word, n, where, bad] of [["hullo", 10, "a", "word"], [10, 10, "a", "word"], ["~a", 10, "a", "word"], ["hello", 9, "a", "n"], ["hello", 21, "a", "n"], ["hello", 15.5, "a", "n"],
        ["hello", "15", "a", "n"], ["hello", 10, "ab", "at"], ["hello", 10, "xa", "at"], ["hello", 10, "/usr/../tmp", "at"], ["hello", 10, "/usr/./bin", "at"]] as const)
        assert.deepEqual(say(word, n, where), [`manifest.action-params@/actions/0/params/${bad}`], `${word} ${n} ${where}`);
      const r = validateManifest(manifestJson({ api: "^1.2", actions: [{ ...action, title: "Greet", type: "test.say", params: { word: "hello", n: 12, at: "a" } }, { ...action, id: "b", params: { x: 1 } }] }), files(), { schemaPath: null, protoWasm: null });
      assert.deepEqual(r.summary.actions, ["Greet (Say hello 12 at a)"]);
      assert.ok(reviewMustCatch({ manifest: r.summary } as CheckReport).some((l) => l.includes("root actions [Greet (Say hello 12 at a)]")));
    } finally {
      delete types["test.say"];
    }
  });

  it("and bathys-proto refuses nothing more", { skip: wasm ? false : "bathys-proto.wasm not built (packages/plugin-cli)" }, () => {
    for (const [over, want] of cases) assert.deepEqual(at(over, wasm), want, JSON.stringify(over));
  });
});
