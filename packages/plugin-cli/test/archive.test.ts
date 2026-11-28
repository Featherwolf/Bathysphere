// SPDX-License-Identifier: MIT
// The deterministic DEFLATE/gzip encoder, the strict decoder, and the .bpk tar layout (SPEC §3.1,
// bathys-store's writer rules). The encoder is checked against zlib in both directions.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { describe, test } from "node:test";
import { deflateRawSync, gunzipSync, gzipSync, inflateRawSync } from "node:zlib";
import { ArchiveError, crc32, deflateRaw, gunzipStrict, gzip, GZIP_HEADER, inflateRaw, packBpk, packTar, paxRecord, readBpk, readTar } from "@bathysphere/plugin-cli";
import { hasCommand, PKG, tmp } from "./helpers.js";

function lcg(seed: number): () => number {
  let s = seed >>> 0;
  return () => {
    s = (Math.imul(s, 1664525) + 1013904223) >>> 0;
    return s;
  };
}

/** Inputs of many shapes: empty, tiny, text, repetitive, random, long runs, mixed, > 64 KiB. */
function corpus(): [string, Uint8Array][] {
  const r = lcg(7);
  const text = readFileSync(join(PKG, "dist", "deflate.js"));
  const out: [string, Uint8Array][] = [
    ["empty", new Uint8Array(0)],
    ["one byte", Uint8Array.of(65)],
    ["two bytes", Uint8Array.of(0, 255)],
    ["zeros 100k", new Uint8Array(100_000)],
    ["abc x 50k", Buffer.from("abc".repeat(50_000))],
    ["source text", text],
    ["source text x3", Buffer.concat([text, text, text])],
    ["random 70k", randomBytes(70_000)],
    ["random 3", randomBytes(3)],
    ["258-byte runs", Buffer.from(Array.from({ length: 2000 }, (_, i) => String.fromCharCode(97 + (i % 26)).repeat(258)).join(""))],
  ];
  for (let k = 0; k < 40; k++) {
    const n = r() % 5000;
    const alphabet = 1 + (r() % 8);
    const b = new Uint8Array(n);
    for (let i = 0; i < n; i++) b[i] = r() % 3 === 0 && i > 40 ? b[i - 1 - (r() % 40)]! : 97 + (r() % alphabet);
    out.push([`lcg ${k} (${n} bytes, alphabet ${alphabet})`, b]);
  }
  return out;
}

describe("DEFLATE", () => {
  test("our output inflates with zlib and with our decoder, for every corpus input", () => {
    for (const [name, data] of corpus()) {
      const d = deflateRaw(data);
      assert.deepEqual(new Uint8Array(inflateRawSync(d)), new Uint8Array(data), `zlib: ${name}`);
      const back = inflateRaw(d);
      assert.deepEqual(back.out, new Uint8Array(data), `ours: ${name}`);
      assert.equal(back.end, d.length, `the stream ends at its last byte: ${name}`);
    }
  });

  test("zlib's output (levels 0, 1, 6, 9) inflates with our decoder", () => {
    for (const [name, data] of corpus()) {
      for (const level of [0, 1, 6, 9]) {
        const z = deflateRawSync(data, { level });
        assert.deepEqual(inflateRaw(z).out, new Uint8Array(data), `${name} level ${level}`);
      }
    }
  });

  test("deterministic, and it compresses about as well as zlib", () => {
    const text = Buffer.concat(corpus().filter(([n]) => n.startsWith("source")).map(([, d]) => d));
    const a = deflateRaw(text);
    assert.deepEqual(deflateRaw(text), a);
    const z = deflateRawSync(text, { level: 9 });
    assert.ok(a.length < z.length * 1.25, `ours ${a.length} vs zlib ${z.length}`);
    // Incompressible data does not grow by more than the stored-block overhead.
    const rnd = randomBytes(200_000);
    // Stored blocks: 5 bytes per block of at most 16,384 symbols.
    assert.ok(deflateRaw(rnd).length <= rnd.length + 5 * Math.ceil(rnd.length / 16384) + 8);
  });

  test("the decoder rejects broken streams", () => {
    const d = deflateRaw(Buffer.from("hello hello hello hello"));
    assert.throws(() => inflateRaw(d.subarray(0, d.length - 2)), /unexpected end/);
    assert.throws(() => inflateRaw(Uint8Array.of(0x07)), /invalid block type/); // BTYPE 3
    assert.throws(() => inflateRaw(Uint8Array.of(0x01, 0x05, 0x00, 0x00, 0x00)), /length check/); // stored, NLEN wrong
    assert.throws(() => inflateRaw(deflateRaw(new Uint8Array(10_000)), 0, 100), /more than 100 bytes/);
  });
});

describe("gzip", () => {
  test("one member with the fixed header; zlib reads it", () => {
    for (const [name, data] of corpus().slice(0, 12)) {
      const g = gzip(data);
      assert.deepEqual(g.subarray(0, 10), GZIP_HEADER, name);
      assert.deepEqual(new Uint8Array(gunzipSync(g)), new Uint8Array(data), name);
      assert.deepEqual(gunzipStrict(g), new Uint8Array(data), name);
    }
    assert.equal(crc32(Buffer.from("123456789")), 0xcbf43926);
  });

  test("strict reading: trailing bytes, a second member, bad CRC or size, reserved flags", () => {
    const g = gzip(Buffer.from("payload"));
    assert.throws(() => gunzipStrict(Buffer.concat([g, Uint8Array.of(0)])), /bytes after the gzip member/);
    assert.throws(() => gunzipStrict(Buffer.concat([g, g])), /bytes after the gzip member/);
    const crc = Buffer.from(g);
    crc[crc.length - 8]! ^= 1;
    assert.throws(() => gunzipStrict(crc), /CRC-32/);
    const size = Buffer.from(g);
    size[size.length - 1]! ^= 1;
    assert.throws(() => gunzipStrict(size), /ISIZE/);
    const flags = Buffer.from(g);
    flags[3] = 0x20;
    assert.throws(() => gunzipStrict(flags), /reserved/);
    // Other writers' headers (with a file name) are read.
    assert.deepEqual(Buffer.from(gunzipStrict(gzipSync(Buffer.from("x")))).toString(), "x");
  });
});

const FILES = new Map<string, Uint8Array>([
  ["manifest.json", Buffer.from('{"manifestVersion":1}\n')],
  ["main.js", Buffer.from("export default 1;\n")],
  ["assets/icon.png", Uint8Array.of(0x89, 0x50, 0x4e, 0x47)],
  ["assets/sub/data.json", Buffer.from("[]")],
  ["i18n/de.json", Buffer.from("{}")],
  ["README.md", Buffer.from("# x\n")],
  ["a-b/c.txt", Buffer.from("x")],
]);

describe("the .bpk tar", () => {
  test("layout: sorted, directories listed first as name/, ustar headers with fixed fields", () => {
    const tar = packTar(FILES);
    const arc = readTar(tar);
    assert.deepEqual(
      arc.entries.map((e) => (e.type === "dir" ? `${e.path}/` : e.path)),
      ["README.md", "a-b/", "a-b/c.txt", "assets/", "assets/icon.png", "assets/sub/", "assets/sub/data.json", "i18n/", "i18n/de.json", "main.js", "manifest.json"],
    );
    for (const e of arc.entries) {
      assert.equal(e.mode, e.type === "dir" ? 0o755 : 0o644);
      assert.deepEqual([e.uid, e.gid, e.mtime], [0, 0, 0]);
    }
    const h = tar.subarray(0, 512);
    assert.equal(Buffer.from(h.subarray(257, 265)).toString("latin1"), "ustar\u000000");
    assert.equal(Buffer.from(h.subarray(100, 108)).toString("latin1"), "0000644\u0000");
    assert.equal(Buffer.from(h.subarray(136, 148)).toString("latin1"), "00000000000\u0000");
    assert.equal(Buffer.from(h.subarray(265, 329)).toString("latin1"), "\u0000".repeat(64), "empty owner names");
    assert.deepEqual(hex(arc.files), hex(FILES));
    assert.equal(tar.length % 512, 0);
    assert.deepEqual(tar.subarray(tar.length - 1024), new Uint8Array(1024), "two zero blocks end it");
  });

  test("long paths: the ustar prefix when they split at a slash, else a pax path record", () => {
    const split = `assets/${"d".repeat(90)}/${"f".repeat(90)}.txt`;
    const nosplit = `assets/${"x".repeat(200)}.txt`;
    const files = new Map<string, Uint8Array>([
      [split, Buffer.from("a")],
      [nosplit, Buffer.from("b")],
    ]);
    const tar = packTar(files);
    const arc = readTar(tar);
    assert.deepEqual(hex(arc.files), hex(files));
    const text = Buffer.from(tar).toString("latin1");
    assert.ok(text.includes(`path=${nosplit}\n`), "a pax record");
    assert.ok(text.includes("././@PaxHeader"));
    assert.equal(paxRecord("path", "abc"), "12 path=abc\n");
    assert.equal(paxRecord("path", "x".repeat(91)), "101 path=" + "x".repeat(91) + "\n");
  });

  test("the tar is byte for byte what bathys-store's own writer produces", () => {
    // sha256 of crates/bathys-store `package::write::pack_tar` for these files (recorded by running
    // the store's writer on a directory with exactly this content; it is GPL code, so it is not
    // linked or run here). The deflate stream differs by design (our own encoder); the tar does not.
    const files = new Map(FILES);
    files.set(`assets/${"d".repeat(90)}/${"f".repeat(90)}.txt`, Buffer.from("a"));
    files.set(`assets/${"x".repeat(200)}.txt`, Buffer.from("b"));
    const tar = packTar(files);
    assert.equal(tar.length, 13824);
    assert.equal(createHash("sha256").update(tar).digest("hex"), "5de05f96f0dcf3918758afcc1d9cbef55618ca0f51ea783f243a152cce81fe16");
  });

  test("deterministic bytes: a byte snapshot of a fixed package", () => {
    const bpk = packBpk(FILES);
    assert.deepEqual(packBpk(new Map([...FILES].reverse())), bpk, "insertion order does not matter");
    const snap = JSON.parse(readFileSync(join(PKG, "test", "snapshots", "archive.json"), "utf8")) as { bytes: number; sha256: string; base64: string };
    if (process.env.UPDATE_SNAPSHOTS === "1") {
      writeFileSync(join(PKG, "test", "snapshots", "archive.json"), `${JSON.stringify({ bytes: bpk.length, sha256: createHash("sha256").update(bpk).digest("hex"), base64: Buffer.from(bpk).toString("base64") }, null, 2)}\n`);
      return;
    }
    assert.equal(Buffer.from(bpk).toString("base64"), snap.base64);
    assert.equal(createHash("sha256").update(bpk).digest("hex"), snap.sha256);
    assert.equal(bpk.length, snap.bytes);
  });

  test("the writer refuses what the store would refuse", () => {
    for (const bad of ["/abs", "a/../b", "./x", "a//b", "sp ace", "ü.txt", "x".repeat(257), ""]) {
      assert.throws(() => packTar(new Map([[bad, Uint8Array.of(1)]])), ArchiveError, bad);
    }
    assert.throws(() => packTar(new Map([["a", Uint8Array.of(1)], ["a/b", Uint8Array.of(1)]])), /both a file and a directory/);
    const many = new Map<string, Uint8Array>();
    for (let i = 0; i < 2001; i++) many.set(`assets/f${i}.txt`, Uint8Array.of(1));
    assert.throws(() => packTar(many), /at most 2000/);
  });

  test("the strict reader refuses links, duplicates, traversal, junk and bad checksums", () => {
    const base = packTar(new Map([["a.txt", Buffer.from("A")]]));
    const withType = (flag: string, name = "a.txt") => {
      const t = Buffer.from(base);
      t.write(name.padEnd(100, "\0"), 0, "latin1");
      t[156] = flag.charCodeAt(0);
      fixSum(t);
      return t;
    };
    assert.throws(() => readTar(withType("2")), /symlink/);
    assert.throws(() => readTar(withType("1")), /hardlink/);
    assert.throws(() => readTar(withType("0", "../a.txt")), /not a valid package path/);
    const dup = Buffer.concat([base.subarray(0, 1024), base]);
    assert.throws(() => readTar(dup), /duplicate path a\.txt/);
    const caseDup = packTar(new Map([["A.txt", Buffer.from("A")], ["b.txt", Buffer.from("b")]]));
    const t2 = Buffer.from(caseDup);
    t2.write("a.txt".padEnd(100, "\0"), 1024, "latin1"); // second entry renamed to a.txt
    fixSum(t2, 1024);
    assert.throws(() => readTar(t2), /duplicate path/);
    const junk = Buffer.concat([base, Buffer.alloc(512, 1)]);
    assert.throws(() => readTar(junk), /after the end-of-archive|not a POSIX/);
    const sum = Buffer.from(base);
    sum[0] = "b".charCodeAt(0);
    assert.throws(() => readTar(sum), /checksum/);
    assert.throws(() => readTar(base.subarray(0, 1024)), /end-of-archive|no end/);
    assert.throws(() => readBpk(gzip(Buffer.alloc(1000))), /whole number|end-of-archive/);
  });

  test("GNU tar and Python's tarfile read the archive identically", (t) => {
    const d = tmp();
    try {
      const bpk = join(d.dir, "x.bpk");
      writeFileSync(bpk, packBpk(FILES));
      if (hasCommand("tar")) {
        const r = spawnSync("tar", ["-tvzf", bpk], { encoding: "utf8" });
        assert.equal(r.status, 0, r.stderr);
        const names = r.stdout.trim().split("\n").map((l) => l.split(/\s+/).pop());
        assert.deepEqual(names, ["README.md", "a-b/", "a-b/c.txt", "assets/", "assets/icon.png", "assets/sub/", "assets/sub/data.json", "i18n/", "i18n/de.json", "main.js", "manifest.json"]);
        assert.ok(r.stdout.split("\n").filter(Boolean).every((l) => / 0\/0 /.test(l) && /1970-01-01 00:00/.test(l)), r.stdout);
      } else t.diagnostic("tar not installed: GNU tar check skipped");
      if (hasCommand("python3")) {
        const py = "import tarfile,sys,json\nt=tarfile.open(sys.argv[1])\nprint(json.dumps([[m.name,m.type.decode(),m.mode,m.uid,m.gid,m.mtime,m.uname,m.gname,(t.extractfile(m).read().hex() if m.isfile() else None)] for m in t.getmembers()]))";
        const r = spawnSync("python3", ["-I", "-c", py, bpk], { encoding: "utf8" });
        assert.equal(r.status, 0, r.stderr);
        const rows = JSON.parse(r.stdout) as [string, string, number, number, number, number, string, string, string | null][];
        for (const [name, type, mode, uid, gid, mtime, uname, gname, hex] of rows) {
          assert.deepEqual([uid, gid, mtime, uname, gname], [0, 0, 0, "", ""]);
          if (type === "5") assert.equal(mode, 0o755);
          else {
            assert.equal(mode, 0o644);
            assert.equal(hex, Buffer.from(FILES.get(name)!).toString("hex"));
          }
        }
        assert.equal(rows.filter((r2) => r2[1] === "0").length, FILES.size);
      } else t.diagnostic("python3 not installed: tarfile check skipped");
    } finally {
      d.cleanup();
    }
  });
});

/** A file map with every value as hex, for comparisons that ignore Buffer vs Uint8Array. */
function hex(m: ReadonlyMap<string, Uint8Array>): Record<string, string> {
  return Object.fromEntries([...m].map(([k, v]) => [k, Buffer.from(v).toString("hex")]));
}

function fixSum(t: Buffer, off = 0): void {
  t.fill(0x20, off + 148, off + 156);
  let s = 0;
  for (let i = off; i < off + 512; i++) s += t[i]!;
  t.write(s.toString(8).padStart(6, "0") + "\0 ", off + 148, "latin1");
}
