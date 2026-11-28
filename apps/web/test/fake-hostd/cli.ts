// SPDX-License-Identifier: GPL-2.0-or-later
/**
 * Run the fake hostd by hand: `npm run fake-hostd -w apps/web -- [--lan] [--port N] [--setting-defs]
 * [--no-catalog]`, then open the printed link. In `--lan` mode it prints a pairing code.
 */
import { DIST, RENDERER, SCHEMA } from "../paths.js";
import { FakeHostd } from "./server.js";

const args = process.argv.slice(2);
const portArg = args.indexOf("--port");
const fake = new FakeHostd({
  distDir: DIST,
  rendererDir: RENDERER,
  schemaPath: SCHEMA,
  lan: args.includes("--lan"),
  settingDefs: args.includes("--setting-defs"),
  noCatalog: args.includes("--no-catalog"),
  ...(portArg >= 0 ? { port: Number(args[portArg + 1]) } : {}),
});
await fake.start();
if (fake.lan) {
  console.log(`fake hostd (LAN, self-signed): ${fake.origin}/`);
  console.log(`pairing code: ${fake.startPairing()} (valid 2 minutes)`);
} else {
  console.log(`fake hostd: ${fake.url}`);
}
const scheduled = new Set<string>();
setInterval(() => {
  for (const c of fake.pendingConsents()) {
    if (scheduled.has(c.consentId)) continue;
    scheduled.add(c.consentId);
    console.log(`consent pending for ${c.plugin.name} ${c.plugin.version}: accepting in 3 s (as Home would after the user's Allow)`);
    setTimeout(() => {
      try {
        fake.answerConsent(c.consentId, true);
      } catch {
        /* already answered */
      }
    }, 3000);
  }
}, 1000).unref?.();
process.on("SIGINT", () => void fake.stop().then(() => process.exit(0)));
