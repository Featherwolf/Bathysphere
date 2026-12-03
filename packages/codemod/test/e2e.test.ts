// SPDX-License-Identifier: MIT
// The synthetic Decky plugin in test/fixtures/mini-decky (every construct the codemod knows) is
// converted, validated and built with bathys-plugin, and then driven in @bathysphere/fake-host like
// a user would: the converted React components keep their state, their handlers reach the broker
// methods they were mapped to, and the generated project's own smoke test passes.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { after, before, describe, test } from "node:test";
import { convert } from "@bathysphere/codemod";
import { FakeHost, textContent } from "@bathysphere/fake-host";
import { callableModule, loadPluginCallable } from "../src/callable";
import { errorsOf, FIXTURES, pluginCli, runtimeBuilt, treeDigest, workDir } from "./helpers";

const input = join(FIXTURES, "mini-decky");
let out: string;
let digest: string;

before(async () => {
  digest = treeDigest(input);
  out = workDir("mini-decky");
  await convert({ input, output: out, stubMissingDeps: true, inputName: "mini-decky" });
});

test("the SteamClient stand-in's callable list is written from the exported plugin-callable list", () => {
  assert.equal(readFileSync(join(out, "src", "decky", "callable.ts"), "utf8"), callableModule(loadPluginCallable()));
  assert.match(readFileSync(join(out, "src", "decky", "steam.ts"), "utf8"), /import \{ CALLABLE \} from "\.\/callable";/);
});

test("the Decky plugin directory is only read", () => {
  assert.equal(treeDigest(input), digest);
});

test("the manifest has the inferred permissions, hosts, panels and icon", () => {
  const m = JSON.parse(readFileSync(join(out, "manifest.json"), "utf8"));
  assert.equal(m.id, "io.github.featherwolf.mini-decky");
  assert.equal(m.name, "Mini Decky");
  assert.equal(m.version, "1.2.3");
  assert.equal(m.license, "MIT");
  assert.deepEqual(m.authors, ["Featherwolf"]);
  assert.deepEqual(m.categories, ["testing", "power-tools"]);
  assert.equal(m.icon, "assets/icon.png");
  assert.deepEqual(m.permissions, ["clipboard.write", "network", "notifications", "steam.apps.launch", "steam.apps.read", "storage", "ui.openUrl"]);
  assert.deepEqual(m.network, ["api.example.com", "cdn.example.net"]);
  assert.deepEqual(m.contributes.panels.map((p: { id: string }) => p.id), ["main", "mini-page"]);
  const report = readFileSync(join(out, "BATHYSPHERE-PORT.md"), "utf8");
  assert.match(report, /`assets\/broken\.png`: not a png file/);
  assert.match(report, /The Decky backend ran \*\*as root\*\*/);
  const backend = readFileSync(join(out, "src", "decky", "backend.ts"), "utf8");
  assert.match(backend, /get_setting: async \(key\?: unknown, arg1\?: unknown\): Promise<unknown> => \(await host\.storage\.get\(String\(key\)\)\) \?\? arg1,/);
  assert.match(backend, /set_tdp: backendMethod\("set_tdp"\)/);
  assert.match(backend, /Goes to: broker methods/);
});

test("bathys-plugin validate and build accept it", () => {
  const v = pluginCli("validate", out, ["--no-review"]);
  assert.equal(v.status, 0, `${errorsOf(v).join("\n")}\n${v.stderr}`);
  const b = pluginCli("build", out);
  assert.equal(b.status, 0, `${errorsOf(b).join("\n")}\n${b.stderr}`);
  const warnings = (b.json?.diagnostics ?? []).filter((d: { severity: string }) => d.severity === "warning").map((d: { code: string }) => d.code);
  assert.deepEqual(warnings, [], "no permission or global warnings");
});

const modes: Array<"vm" | "native"> = runtimeBuilt() ? ["vm", "native"] : ["vm"];
for (const mode of modes) {
  describe(`the converted plugin in fake-host (${mode})`, () => {
    let host: FakeHost;
    before(async () => {
      host = await FakeHost.start({
        pluginDir: join(out, "dist"),
        mode,
        fixtures: {
          net: { routes: [{ url: /https:\/\/(api\.example\.com|cdn\.example\.net)\//, response: { status: 200, body: "{}" } }] },
          dialogs: { confirm: [true], openUrl: [true] },
        },
      });
    });
    after(async () => host?.stop());

    const tree = () => host.surface("panel", "main")!.tree;
    const params = (method: string) => host.callsTo(method).map((c) => c.params as Record<string, unknown>);
    const node = (q: Parameters<FakeHost["click"]>[0]) => host.surface("panel", "main")!.find(q as never);
    const settled = async (pred: () => boolean): Promise<void> => {
      await host.settle();
      await host.waitFor(pred, 5000);
    };

    test("the main panel renders the Decky content", async () => {
      const s = await host.render("panel", "main");
      assert.equal(s.errorCard, undefined, JSON.stringify(s.errorCard));
      await settled(() => /Ticks 1/.test(textContent(tree())));
      assert.equal(tree().title, "Mini Decky");
      const text = textContent(tree());
      for (const t of ["Main", "Enabled", "Level", "Mode", "Name", "Remember", "Actions", "Count 0", "First tab", "Status", "Inner", "Working"]) assert.match(text, new RegExp(t), t);
      assert.equal(node({ type: "slider" })?.valueLabel, "5 W");
      assert.equal(node({ type: "select" })?.value, "number:2");
      assert.equal(node({ type: "field" })?.value, "fancy", "context reached the consumer");
      assert.equal(node({ type: "image" })?.src, "asset:assets/icon.png");
    });

    test("state, class components and uncontrolled controls update on events", async () => {
      await host.click("Count 0");
      await settled(() => !!node({ label: "Count 1" }));
      await host.click("Enabled");
      await settled(() => node({ label: "Enabled" })?.value === true);
      await host.change("Mode", "number:1");
      await settled(() => node({ type: "select" })?.value === "number:1");
      await host.change("Name", "steam");
      await settled(() => node({ type: "textField" })?.value === "steam");
      await host.click("Remember");
      await settled(() => node({ label: "Remember" })?.value === true);
      const tabsWith = (id: string) => (n: { type: string; tabs?: Array<{ id: string }> }) => n.type === "tabs" && !!n.tabs?.some((t) => t.id === id);
      await host.change(tabsWith("two") as never, "two");
      await settled(() => /Second tab/.test(textContent(tree())));
      // SidebarNavigation → tabs whose selection the runtime keeps (useState inside the stand-in).
      assert.match(textContent(tree()), /Page A/);
      await host.change(tabsWith("1") as never, "1");
      await settled(() => /Page B/.test(textContent(tree())));
    });

    test("a Python call rejects with ENOTSUP and the UI takes its error path", async () => {
      await host.click("Scale");
      await settled(() => !!node({ label: "Product -1" }));
      assert.ok(host.pluginLogs().some((l) => /scale\(\) called; it has not been ported/.test(l.msg)));
    });

    test("ConfirmModal → ui.confirm, then toaster.toast → toasts.show", async () => {
      await host.click("Ask");
      await settled(() => host.toasts.length > 0);
      assert.deepEqual(params("ui.confirm").map((p) => [p.title, p.ok]), [["Really?", "Yes"]]);
      assert.deepEqual(host.toasts.map((t) => [t.title, t.body]), [["Confirmed", "done"]]);
    });

    test("external links, fetches, localStorage and the clipboard reach the broker", async () => {
      await host.click("Help");
      await host.settle();
      assert.deepEqual(params("ui.openUrl").map((p) => p.url), ["https://example.com/help"]);
      await host.click("Fetch");
      await host.settle();
      assert.deepEqual(params("net.fetch").map((p) => p.url), ["https://api.example.com/v1/news", "https://cdn.example.net/x.json"]);
      await host.click("Store");
      await host.waitFor(() => host.callsTo("storage.set").length > 0, 5000);
      assert.deepEqual(host.state.storage.get("decky.localStorage"), { seen: "1" });
      assert.equal(host.callsTo("clipboard.write").length, 1);
    });

    test("Navigate to a registered route opens it in a modal; the route is a panel too", async () => {
      await host.click("Open page");
      await host.waitFor(() => host.modal !== undefined, 5000);
      await host.settle();
      assert.match(textContent(host.modal!.tree), /A full page/);
      await host.closeModal();
      const page = await host.render("panel", "mini-page");
      assert.equal(page.errorCard, undefined);
      assert.equal(page.tree.title, "Mini Page");
      assert.match(textContent(page.tree), /A full page/);
    });

    test("L3-only constructs are reported in the log, and nothing broke the sandbox", () => {
      const logs = host.pluginLogs().map((l) => l.msg).join("\n");
      assert.match(logs, /routerHook\.addPatch\("\/library\/app\/:appid"\)/);
      assert.match(logs, /afterPatch/);
      assert.deepEqual(host.crashes, []);
      assert.deepEqual(host.problems.filter((p) => p.kind !== "late-reply" && p.kind !== "dropped-tree"), []);
    });
  });
}

test("the generated project's own smoke test passes (bathys-plugin test)", () => {
  const r = pluginCli("test", out, ["--mode", "vm"]);
  assert.equal(r.status, 0, `${r.stdout}\n${r.stderr}`);
  assert.match(r.stdout, /panel main renders/);
  assert.match(r.stdout, /panel mini-page renders/);
});
