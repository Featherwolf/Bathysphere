// SPDX-License-Identifier: MIT
import assert from "node:assert/strict";
import { test } from "node:test";
import { analyzePython } from "@bathysphere/codemod";

const MAIN = `import os
import subprocess
import decky
from helper import power

URL = "https://api.example.org/v1"

def helper_fetch():
    import requests
    return requests.get(URL)

class Plugin:
    async def get_setting(self, key, default):
        return self.settings.getSetting(key, default)

    async def set_setting(self, key, value):
        self.settings.setSetting(key, value)

    async def scale(self, value: int,
                    factor: int = 2) -> int:
        # a comment inside
        return value * factor

    async def news(self):
        return helper_fetch()

    async def tdp(self, watts):
        return power.write(watts)

    async def restart(self):
        subprocess.run(["systemctl", "restart", "foo.service"])

    def sync_names(self, *names, **kw):
        return [n for n in names]

    async def _helper(self):
        pass

    async def _main(self):
        decky.emit("tick", 1)
        self.loop.create_task(self.news())

    async def _unload(self):
        pass

class Other:
    def not_a_method_of_plugin(self):
        pass
`;

const MODULES = new Map([["power", 'def write(w):\n    open("/sys/class/powercap/intel-rapl:0/constraint_0_power_limit_uw", "w").write(str(w))\n']]);

test("methods of class Plugin, their parameters and lifecycle methods", () => {
  const r = analyzePython(MAIN, false, MODULES);
  assert.equal(r.found, true);
  assert.equal(r.pluginClass, true);
  assert.deepEqual(r.methods.map((m) => m.name), ["get_setting", "set_setting", "scale", "news", "tdp", "restart", "sync_names"]);
  assert.deepEqual(r.methods.find((m) => m.name === "scale")?.params, ["value", "factor"]);
  assert.deepEqual(r.methods.find((m) => m.name === "sync_names")?.params, ["names", "kw"]);
  assert.equal(r.methods.find((m) => m.name === "sync_names")?.async, false);
  assert.deepEqual(r.lifecycle.map((l) => l.name), ["_main", "_unload"]);
  assert.ok(r.lifecycle[0]!.tags.includes("emits events"));
  assert.deepEqual(r.emits, ["tick"]);
  assert.deepEqual(r.urls, ["https://api.example.org/v1"]);
});

test("what each method does decides where it goes", () => {
  const r = analyzePython(MAIN, false, MODULES);
  const m = (n: string) => r.methods.find((x) => x.name === n)!;
  assert.equal(m("scale").destination, "plugin");
  assert.deepEqual(m("scale").tags, []);
  assert.ok(m("news").tags.includes("network"), "a helper function's network use counts");
  assert.equal(m("news").destination, "plugin");
  assert.ok(m("tdp").tags.includes("sysfs"), "a py_modules helper's sysfs write counts");
  assert.equal(m("tdp").destination, "broker");
  assert.deepEqual(m("restart").commands, ["systemctl"]);
  assert.equal(m("restart").destination, "instructions");
  assert.match(m("restart").suggestion, /contributes\.instructions/);
});

test("a method that only reads or writes one setting gets a storage implementation", () => {
  const r = analyzePython(MAIN);
  assert.deepEqual(r.methods.find((x) => x.name === "get_setting")?.storage, { kind: "get", keyParam: "key", defaultParam: "default" });
  assert.deepEqual(r.methods.find((x) => x.name === "set_setting")?.storage, { kind: "set", keyParam: "key", valueParam: "value" });
  assert.equal(r.methods.find((x) => x.name === "get_setting")?.destination, "storage");
});

test("a root backend's commands go to instructions; hardware to the broker or a provider", () => {
  const root = analyzePython(`class Plugin:\n    async def fan(self, v):\n        subprocess.run(["ryzenadj", "--stapm-limit", str(v)])\n    async def ls(self):\n        return subprocess.check_output(["ls", "/tmp"])\n`, true);
  assert.equal(root.methods[0]!.destination, "provider");
  assert.equal(root.methods[1]!.destination, "instructions");
  assert.match(root.methods[1]!.suggestion, /as root/);
});

test("no main.py", () => {
  const r = analyzePython(undefined);
  assert.equal(r.found, false);
  assert.deepEqual(r.methods, []);
});
