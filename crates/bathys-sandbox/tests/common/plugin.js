// SPDX-License-Identifier: GPL-2.0-or-later
// Test plugin for the bathys-sandbox integration tests. It uses the runtime bridge directly
// (no SDK). Misbehaviour is triggered with `command` ids:
//   spin                 loop forever
//   busy:<ms>            busy-wait <ms> milliseconds, then reply
//   flood:<n>:<bytes>    write <n> log lines of about <bytes> bytes, then reply
//   flood-forever        write log lines forever
//   alloc                allocate until memory runs out
//   hold:<mb>            allocate and keep <mb> MiB
//   recurse              unbounded recursion
//   native:<name>:<mb>   atob, btoa, TextDecoder (decode) or URL (url: a long path,
//                        urlhost: a long upper-case host) on about <mb> MiB
let clicks = 0;
const kept = [];

const tree = () => ({
  type: "panel",
  children: [
    { type: "text", text: `clicks: ${clicks}` },
    { type: "button", label: "Click", onClick: "h:1" },
  ],
});

function busy(ms) {
  const end = Date.now() + ms;
  let n = 0;
  while (Date.now() < end) n++;
  return n;
}

function command(id) {
  const [name, a, b] = id.split(":");
  switch (name) {
    case "spin":
      for (;;) {}
    case "busy":
      return { spins: busy(Number(a)) };
    case "flood": {
      const line = "x".repeat(Number(b));
      for (let i = 0; i < Number(a); i++) console.log(line);
      return { lines: Number(a) };
    }
    case "flood-forever": {
      const line = "y".repeat(4096);
      for (;;) console.log(line);
    }
    case "alloc": {
      const hog = [];
      for (;;) hog.push(new Float64Array(1 << 16).fill(1.5));
    }
    case "hold": {
      for (let i = 0; i < Number(a); i++) kept.push(new Uint8Array(1 << 20).fill(7));
      return { held: kept.length };
    }
    case "recurse": {
      const f = (n) => f(n + 1) + 1;
      return f(0);
    }
    case "deep-json":
      // What a hostile server's body would do to a plugin that parses it.
      return JSON.parse("[".repeat(Number(a)) + "]".repeat(Number(a)));
    case "redos":
      // A catastrophic regex on a short input: exponential backtracking.
      return /^(a+)+$/.test("a".repeat(Number(a)) + "!");
    case "native": {
      // A native that builds a buffer of about <b> MiB outside the QuickJS heap.
      const n = Number(b) << 20;
      switch (a) {
        case "atob":
          return atob("A".repeat(n)).length;
        case "btoa":
          return btoa("A".repeat(n)).length;
        case "decode":
          return new TextDecoder().decode(new Uint8Array(n).fill(0xff)).length;
        case "url":
          // Spaces in a path are percent-encoded: the serialization is three times the input, in
          // a buffer the url crate grows by doubling.
          return new URL("http://x/" + " ".repeat(n) + "a").href.length;
        case "urlhost":
          // A host outside [a-z.] goes through IDNA, four bytes per character.
          return new URL("http://" + "A".repeat(n) + "/").href.length;
        default:
          throw Object.assign(new Error(`unknown native ${a}`), { code: "EINVAL" });
      }
    }
    default:
      throw Object.assign(new Error(`unknown command ${id}`), { code: "EINVAL" });
  }
}

__bathys.onInvoke((method, p) => {
  switch (method) {
    case "render":
      return tree();
    case "ui.event":
      clicks++;
      __bathys.pushTree(p.surface, p.id, tree(), p.inst);
      return {};
    case "command":
      return command(p.id);
    default:
      return {};
  }
});
