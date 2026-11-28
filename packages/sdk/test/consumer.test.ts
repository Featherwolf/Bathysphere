// SPDX-License-Identifier: MIT
// Typechecks a small plugin project against the *published* shape of the package: it resolves
// @bathysphere/sdk through node_modules and the package.json "exports"/"types"/"typesVersions"
// (no tsconfig paths), with skipLibCheck off, for several module-resolution and JSX settings.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { describe, test } from "node:test";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const tsc = createRequire(import.meta.url).resolve("typescript/bin/tsc");

const MAIN = `// SPDX-License-Identifier: MIT
import { definePlugin, host, ui, asset, Panel, Section, Text, Button, Toggle, Callout, Card, Setting, HostError, type FetchResponse } from "@bathysphere/sdk";

let count = 0;
let on = false;

host.events.on("battery.changed", ({ percent }) => void percent.toFixed(0));

// Runtime globals (SPEC §5.2), typed by "@bathysphere/sdk/runtime-globals".
const timer: number = setInterval(() => console.log("tick", count), 1000);
clearInterval(timer);
setTimeout(() => console.warn("later"), 10);
queueMicrotask(() => console.debug(btoa(atob("aGk=")), new TextDecoder().decode(new TextEncoder().encode("x"))));
const copy: { a: number } = structuredClone({ a: 1 });
void copy;
const u = new URL("https://api.example.com/notes?q=1");
u.searchParams.set("page", "2");
const host1: string = u.hostname + new URLSearchParams({ a: "b" }).toString();
void host1;

export default definePlugin({
  async activate({ settings }) {
    count = (await host.storage.get<number>("count")) ?? Number(settings.start ?? 0);
  },
  panels: {
    main: (ctx) => (
      <Panel title="Counter">
        <Section title="Now">
          <Text variant="heading">Count: {count}</Text>
          <Button variant="primary" onClick={async () => { count++; await host.storage.set("count", count); }}>Add</Button>
          <Toggle label="On" value={on} onChange={(v) => { on = v; void ctx.refresh(); }} />
          <image src={asset("assets/icon.png")} alt="icon" />
          <Callout tone="warn" title="Heads up">Restart Steam to apply.</Callout>
          <Card onClick={async () => { if (await host.ui.confirm({ title: "Reset?", body: "Back to zero.", ok: "Reset", destructive: true })) count = 0; }}>
            <Text date={1700000000} dateStyle="long" />
          </Card>
          <Setting key="start" />
          <Button actions={{ secondary: { label: "Info", handler: () => host.ui.details({ title: "Counter", body: String(count) }) } }} onClick={() => void host.ui.modal.open(ctx, () => ui.panel({ title: "Modal" }, ui.text(String(count))))}>Open</Button>
        </Section>
      </Panel>
    ),
  },
  gamePageSections: {
    notes: async ({ appid, name }) => {
      void name.length;
      const res: FetchResponse = await host.net.fetch(\`https://api.example.com/notes/\${appid}\`);
      const notes = res.ok ? await res.json<string[]>() : [];
      return ui.panel({ title: "Notes" }, notes.map((n) => ui.text(n)));
    },
  },
  commands: {
    reset: async () => {
      try { await host.storage.delete("count"); } catch (e) { if (e instanceof HostError && e.code === "EPERM") return; throw e; }
    },
  },
});
`;

interface Variant {
  name: string;
  compilerOptions: Record<string, unknown>;
  packageType?: "module";
}

const variants: Variant[] = [
  { name: "bundler + react-jsx", compilerOptions: { module: "ESNext", moduleResolution: "Bundler", jsx: "react-jsx" } },
  { name: "bundler + react-jsxdev", compilerOptions: { module: "ESNext", moduleResolution: "Bundler", jsx: "react-jsxdev" } },
  { name: "node16 + react-jsx", compilerOptions: { module: "Node16", moduleResolution: "Node16", jsx: "react-jsx" }, packageType: "module" },
  { name: "node10 (typesVersions) + react-jsx", compilerOptions: { module: "ESNext", moduleResolution: "Node10", jsx: "react-jsx" } },
];

describe("consumer project typechecks against the built package", () => {
  for (const v of variants) {
    test(v.name, (t) => {
      // Outside the package: the node_modules symlink points back at the package root, and a
      // cycle inside the repo would trap tools that follow symlinks.
      const dir = mkdtempSync(join(tmpdir(), "bathys-sdk-consumer-"));
      t.after(() => rmSync(dir, { recursive: true, force: true }));
      mkdirSync(join(dir, "node_modules", "@bathysphere"), { recursive: true });
      symlinkSync(root, join(dir, "node_modules", "@bathysphere", "sdk"), "dir");
      writeFileSync(join(dir, "package.json"), JSON.stringify({ name: "consumer", private: true, ...(v.packageType ? { type: v.packageType } : {}) }));
      writeFileSync(join(dir, "main.tsx"), MAIN);
      writeFileSync(
        join(dir, "tsconfig.json"),
        JSON.stringify({
          compilerOptions: {
            target: "ES2022",
            lib: ["ES2023"],
            types: ["@bathysphere/sdk/runtime-globals"],
            strict: true,
            noEmit: true,
            skipLibCheck: false,
            jsxImportSource: "@bathysphere/sdk",
            ...v.compilerOptions,
          },
          files: ["main.tsx"],
        }),
      );
      const r = spawnSync(process.execPath, [tsc, "-p", dir], { encoding: "utf8" });
      assert.equal(r.status, 0, `tsc failed:\n${r.stdout}\n${r.stderr}`);
    });
  }
});
