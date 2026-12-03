// SPDX-License-Identifier: GPL-2.0-or-later
// Runs the fake hostd's transcripts (.test-out/transcripts/*.jsonl, written by the browser tests)
// through bathys-proto (test/proto-check/main.rs): every request the web UI sent, every result and
// push the fake sent, every delivered tree. The checker is compiled with rustc against the
// workspace's compiled bathys-proto (target/debug/deps, or $CARGO_TARGET_DIR/debug/deps), so no
// extra cargo build is needed; build it with `cargo build -p bathys-proto` first if there is none.
// Exit 0: all valid. Exit 1: a message does not match bathys-proto. Exit 2: could not run (no
// rustc or no compiled bathys-proto newer than its sources); this is reported, never a pass.
import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readdirSync, statSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const repo = join(root, "..", "..");
// The same target directory cargo uses.
const target = process.env.CARGO_TARGET_DIR ? resolve(repo, process.env.CARGO_TARGET_DIR) : join(repo, "target");
const deps = join(target, "debug", "deps");
const out = join(root, ".test-out");
const transcripts = join(out, "transcripts");
const bin = join(out, "proto-check");

function newestSource(dir) {
  let t = 0;
  for (const name of readdirSync(dir)) {
    const p = join(dir, name);
    const s = statSync(p);
    t = Math.max(t, s.isDirectory() ? newestSource(p) : s.mtimeMs);
  }
  return t;
}

function build() {
  if (!existsSync(deps)) return `no ${deps} (run cargo build -p bathys-proto)`;
  try {
    execFileSync("rustc", ["--version"], { stdio: "ignore" });
  } catch {
    return "no rustc";
  }
  const srcTime = Math.max(newestSource(join(repo, "crates/bathys-proto/src")), statSync(join(repo, "crates/bathys-proto/Cargo.toml")).mtimeMs);
  const pick = (prefix) =>
    readdirSync(deps)
      .filter((f) => f.startsWith(prefix) && f.endsWith(".rlib"))
      .map((f) => ({ f: join(deps, f), t: statSync(join(deps, f)).mtimeMs }))
      .sort((a, b) => b.t - a.t);
  const protos = pick("libbathys_proto-").filter((x) => x.t >= srcTime);
  if (protos.length === 0) return "no compiled bathys-proto newer than its sources (run cargo build -p bathys-proto)";
  const jsons = pick("libserde_json-");
  for (const p of protos.slice(0, 4)) {
    for (const j of jsons) {
      const r = spawnSync(
        "rustc",
        ["--edition=2021", "-O", "-C", "debuginfo=0", "--crate-name", "proto_check", "-o", bin, "-L", `dependency=${deps}`, "--extern", `bathys_proto=${p.f}`, "--extern", `serde_json=${j.f}`, join(root, "test/proto-check/main.rs")],
        { encoding: "utf8" },
      );
      if (r.status === 0) return null;
    }
  }
  return "rustc could not link the checker against the compiled bathys-proto";
}

mkdirSync(out, { recursive: true });
const files = existsSync(transcripts) ? readdirSync(transcripts).filter((f) => f.endsWith(".jsonl")).map((f) => join(transcripts, f)) : [];
if (files.length === 0) {
  console.error("proto-check: no transcripts; run the browser tests first");
  process.exit(2);
}
const why = build();
if (why) {
  console.error(`proto-check: NOT RUN: ${why}`);
  process.exit(2);
}
// Negative control: the checker must reject what bathys-proto rejects (each line is one failure).
const bad = join(out, "proto-check-negative.jsonl");
const entry = { id: "a.b.c", name: "A", version: "1.0.0", enabled: true, state: "running", robustness: "outsideSteam", source: "catalog", contributes: {}, permissions: [], granted: [], surfaces: [], lateReplies: 0 };
const negatives = [
  { kind: "result", op: "plugins.list", v: [{ ...entry, sleeping: true }] }, // a field that is not in v1.1
  { kind: "result", op: "plugins.list", v: [{ ...entry, state: "sleeping" }] },
  { kind: "request", op: "surface.open", v: { plugin: "a.b.c", surface: "gamePageSection", id: "x", ctx: {} } }, // needs ctx.appid
  { kind: "request", op: "dialog.answer", v: { dialogId: "nothex", value: true } },
  { kind: "push", op: "toast", v: { ev: "toast", p: { plugin: "a.b.c", title: "no pluginName" } } },
  { kind: "tree", op: "bad", v: { type: "button", label: "not a panel root", onClick: "h:1" } },
];
writeFileSync(bad, negatives.map((x) => JSON.stringify(x)).join("\n") + "\n");
const neg = spawnSync(bin, [bad], { encoding: "utf8" });
const negFailures = (neg.stdout.match(/"failures":(\d+)/) ?? [])[1];
if (neg.status !== 1 || Number(negFailures) !== negatives.length) {
  console.error(`proto-check: the negative control was not rejected as expected (exit ${neg.status}, failures ${negFailures} of ${negatives.length})`);
  process.exit(1);
}
console.log(`negative control: ${negatives.length} of ${negatives.length} invalid messages rejected`);

const r = spawnSync(bin, files, { encoding: "utf8" });
process.stdout.write(r.stdout);
process.stderr.write(r.stderr);
process.exit(r.status ?? 1);
