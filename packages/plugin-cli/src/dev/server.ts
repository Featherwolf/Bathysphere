// SPDX-License-Identifier: MIT
/**
 * `bathys-plugin dev`: watch the project, rebuild on every change, run the package in
 * `@bathysphere/fake-host`, and serve a preview page that draws the plugin with
 * `@bathysphere/renderer` in a 1280x800 frame (the Steam Deck's screen), driven by keyboard or a
 * gamepad (the renderer's focus engine, SPEC §6.6).
 *
 * The page talks to fake-host's preview API (`startPreview`: `/state`, `/events`, `/api/*`,
 * `/media`, `/renderer/*`), which this server proxies, so the page survives the host being
 * replaced. Hot reload: a rebuild with the same manifest restarts the plugin in the same host
 * (storage and the fake world are kept, open surfaces are rendered again and focus is restored by
 * key); a changed manifest starts a new host. A failed build leaves the last good plugin running
 * and shows the errors over the frame. `/dev/events` streams build and reload events. The server
 * listens on 127.0.0.1 only.
 */
import { existsSync, readFileSync, watch, type FSWatcher } from "node:fs";
import { createServer, request, type IncomingMessage, type Server, type ServerResponse } from "node:http";
import type { AddressInfo } from "node:net";
import { relative, sep } from "node:path";
import { FakeHost, rendererDist, startPreview, type PreviewServer } from "@bathysphere/fake-host";
import { buildProject } from "../build.js";
import { formatDiagnostics, type Diagnostic } from "../diagnostics.js";
import { isInside, type Project } from "../project.js";
import { devPage } from "./page.js";

export interface DevOptions {
  /** Open the first panel (else Quick Access tab) when a host starts (default true). */
  openFirst?: boolean;
  /** Port (default 5175; 0 = any free port). */
  port?: number;
  /** The port was asked for explicitly: do not fall back to a free one when it is taken. */
  portExplicit?: boolean;
  mode?: "auto" | "native" | "vm";
  renderer?: "auto" | "builtin";
  /** Fixtures for the fake world (a JSON file, read again for every new host). */
  fixtures?: string;
  locale?: string;
  /** Status lines (default: none). */
  log?: (line: string) => void;
  /** Copy plugin logs to stderr (default false). */
  echoLogs?: boolean;
  /** Quiet time after a change before rebuilding (default 120 ms). */
  debounceMs?: number;
}

export interface BuildStatus {
  ok: boolean;
  at: number;
  ms: number;
  diagnostics: Diagnostic[];
  mainBytes?: number;
}

export interface DevEvent {
  type: "build" | "reload" | "error";
  generation: number;
  build?: BuildStatus;
  message?: string;
  /** For `reload`: `restart` (same host) or `new-host` (the manifest changed). */
  how?: "restart" | "new-host" | "start";
}

export interface DevServer {
  url: string;
  /** The current fake host (undefined while no build has succeeded or the plugin failed to start). */
  readonly host: FakeHost | undefined;
  /** Increases on every reload. */
  readonly generation: number;
  readonly lastBuild: BuildStatus | undefined;
  /** Rebuilds now (what a file change does). */
  rebuild(): Promise<void>;
  /** Resolves on the next event matching `pred`. */
  next(pred?: (e: DevEvent) => boolean, timeoutMs?: number): Promise<DevEvent>;
  close(): Promise<void>;
}

const IGNORED_DIRS = ["node_modules", ".git"];

export async function startDev(project: Project, opts: DevOptions = {}): Promise<DevServer> {
  const log = opts.log ?? (() => {});
  let host: FakeHost | undefined;
  let preview: PreviewServer | undefined;
  let upstream: URL | undefined;
  let runningManifest: string | undefined;
  let generation = 0;
  let lastBuild: BuildStatus | undefined;
  let closed = false;
  const sse = new Set<ServerResponse>();
  const proxiedStreams = new Set<ServerResponse>();
  const waiters: { pred: (e: DevEvent) => boolean; resolve: (e: DevEvent) => void }[] = [];
  const rendererAvailable = opts.renderer !== "builtin" && rendererDist() !== undefined;

  const emit = (e: DevEvent) => {
    const text = `event: dev\ndata: ${JSON.stringify(e)}\n\n`;
    for (const c of sse) c.write(text);
    for (const w of waiters.splice(0)) {
      if (w.pred(e)) w.resolve(e);
      else waiters.push(w);
    }
  };

  const readFixtures = () => (opts.fixtures ? (JSON.parse(readFileSync(opts.fixtures, "utf8")) as Record<string, unknown>) : undefined);

  const stopHost = async () => {
    for (const r of proxiedStreams) r.end();
    proxiedStreams.clear();
    const p = preview;
    const h = host;
    preview = undefined;
    host = undefined;
    upstream = undefined;
    if (p) await p.close();
    if (h) await h.stop();
  };

  const startHost = async () => {
    const fixtures = readFixtures();
    const h = await FakeHost.start({
      pluginDir: project.outDir,
      mode: opts.mode ?? "auto",
      unscriptedDialogs: "wait",
      echoLogs: opts.echoLogs ?? false,
      ...(fixtures ? { fixtures: fixtures as never } : {}),
      ...(opts.locale ? { locale: opts.locale } : {}),
    });
    let p: Awaited<ReturnType<typeof startPreview>>;
    try {
      p = await startPreview(h, { port: 0, renderer: opts.renderer ?? "auto" });
    } catch (e) {
      await h.stop(); // not left running behind a preview that never opened
      throw e;
    }
    host = h;
    preview = p;
    upstream = new URL(p.url);
  };

  let building: Promise<void> | undefined;
  let again = false;

  const rebuildOnce = async () => {
    const t0 = Date.now();
    const r = await buildProject(project, { review: false });
    const status: BuildStatus = { ok: r.written, at: Date.now(), ms: Date.now() - t0, diagnostics: r.diagnostics.filter((d) => d.severity !== "info"), ...(r.size ? { mainBytes: r.size.main.bytes } : {}) };
    lastBuild = status;
    emit({ type: "build", generation, build: status });
    if (!r.written) {
      log(`build failed:\n${formatDiagnostics(status.diagnostics.filter((d) => d.severity === "error"))}`);
      return;
    }
    log(`built ${r.summary?.main ?? "main.js"} (${status.mainBytes ?? 0} bytes) in ${status.ms} ms`);
    // The manifest and the fixtures decide the host: a change to either needs a new one.
    let manifest = readFileSync(project.manifestPath, "utf8");
    if (opts.fixtures && existsSync(opts.fixtures)) manifest += `\u0000${readFileSync(opts.fixtures, "utf8")}`;
    try {
      let how: DevEvent["how"];
      if (host && manifest === runningManifest) {
        await host.restart();
        how = "restart";
      } else {
        how = host ? "new-host" : "start";
        await stopHost();
        await startHost();
      }
      runningManifest = manifest;
      generation++;
      // A new host has no surface open: open the first panel (else the first Quick Access tab) so
      // the page does not start on an empty frame. A restart keeps what was open.
      if (how !== "restart" && opts.openFirst !== false) {
        const c = host!.manifest.contributes;
        const first = c?.panels?.[0] ? { surface: "panel" as const, id: c.panels[0].id } : c?.quickAccessTabs?.[0] ? { surface: "quickAccessTab" as const, id: c.quickAccessTabs[0].id } : undefined;
        if (first) {
          try {
            await host!.render(first.surface, first.id);
          } catch (e) {
            log(`could not open ${first.surface} ${first.id}: ${e instanceof Error ? e.message : String(e)}`);
          }
        }
      }
      log(`${how === "restart" ? "reloaded" : "started"} ${host!.manifest.name} in ${host!.mode} mode (generation ${generation})`);
      emit({ type: "reload", generation, how });
    } catch (e) {
      const message = e instanceof Error ? e.message : String(e);
      log(`the plugin did not start: ${message}`);
      emit({ type: "error", generation, message });
    }
  };

  const rebuild = async (): Promise<void> => {
    if (closed) return;
    if (building) {
      again = true;
      return building;
    }
    building = (async () => {
      try {
        do {
          again = false;
          await rebuildOnce();
        } while (again && !closed);
      } finally {
        building = undefined;
      }
    })();
    return building;
  };

  // --- HTTP ----------------------------------------------------------------------------------

  const status = () => ({
    generation,
    build: lastBuild ?? null,
    running: !!host,
    plugin: host ? { id: host.manifest.id, name: host.manifest.name, mode: host.mode } : null,
    renderer: rendererAvailable ? "renderer" : "builtin",
    viewport: { width: 1280, height: 800 },
  });

  const proxy = (req: IncomingMessage, res: ServerResponse, path: string) => {
    if (!upstream) {
      res.writeHead(503, { "content-type": "application/json", "cache-control": "no-store" });
      res.end(JSON.stringify({ ok: false, error: lastBuild && !lastBuild.ok ? "the build failed; fix the errors and save" : "the plugin is not running" }));
      return;
    }
    const isStream = path === "/events";
    const up = request(
      { host: upstream.hostname, port: upstream.port, path, method: req.method, headers: { ...req.headers, host: upstream.host } },
      (ur) => {
        res.writeHead(ur.statusCode ?? 502, ur.headers);
        if (isStream) {
          proxiedStreams.add(res);
          res.on("close", () => {
            proxiedStreams.delete(res);
            ur.destroy();
          });
        }
        ur.pipe(res);
      },
    );
    up.on("error", (e) => {
      if (!res.headersSent) res.writeHead(502, { "content-type": "application/json" });
      res.end(JSON.stringify({ ok: false, error: e.message }));
    });
    req.pipe(up);
  };

  const server: Server = createServer((req, res) => {
    const url = new URL(req.url ?? "/", "http://127.0.0.1");
    if (req.method === "GET" && url.pathname === "/") {
      res.writeHead(200, { "content-type": "text/html; charset=utf-8", "cache-control": "no-store", "x-content-type-options": "nosniff" });
      res.end(devPage({ renderer: rendererAvailable }));
      return;
    }
    if (req.method === "GET" && url.pathname === "/dev/status") {
      res.writeHead(200, { "content-type": "application/json", "cache-control": "no-store" });
      res.end(JSON.stringify(status()));
      return;
    }
    if (req.method === "GET" && url.pathname === "/dev/events") {
      res.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-store", connection: "keep-alive" });
      res.write(`retry: 300\nevent: status\ndata: ${JSON.stringify(status())}\n\n`);
      sse.add(res);
      req.on("close", () => sse.delete(res));
      return;
    }
    if (req.method === "POST" && url.pathname === "/dev/rebuild") {
      void rebuild();
      res.writeHead(202, { "content-type": "application/json" });
      res.end(JSON.stringify({ ok: true }));
      return;
    }
    // fake-host's own preview page (the fallback when the renderer is missing).
    if (url.pathname === "/fallback" || url.pathname === "/fallback/") return proxy(req, res, "/");
    return proxy(req, res, url.pathname + url.search);
  });

  const listen = (port: number) =>
    new Promise<void>((resolve, reject) => {
      const onError = (e: Error) => {
        server.off("listening", onListening);
        reject(e);
      };
      const onListening = () => {
        server.off("error", onError);
        resolve();
      };
      server.once("error", onError);
      server.once("listening", onListening);
      server.listen(port, "127.0.0.1");
    });
  const wanted = opts.port ?? 5175;
  try {
    await listen(wanted);
  } catch (e) {
    if ((e as NodeJS.ErrnoException).code !== "EADDRINUSE" || opts.portExplicit || wanted === 0) throw e;
    log(`port ${wanted} is in use; using a free port`);
    await listen(0);
  }
  const url = `http://127.0.0.1:${(server.address() as AddressInfo).port}/`;

  // --- watching ------------------------------------------------------------------------------

  let timer: NodeJS.Timeout | undefined;
  const ignored = (abs: string) =>
    isInside(project.outDir, abs) ||
    isInside(project.workDir, abs) ||
    IGNORED_DIRS.some((d) => isInside(`${project.root}${sep}${d}`, abs)) ||
    abs.endsWith(".bpk") ||
    /(^|[\\/])\.[^\\/]*\.tmp$|\.bpk\.tmp$/.test(abs) ||
    relative(project.root, abs).split(sep).some((s) => s.startsWith(".") && s !== ".");
  const watcher: FSWatcher = watch(project.root, { recursive: true }, (_event, file) => {
    if (closed || !file) return;
    const abs = `${project.root}${sep}${file.toString()}`;
    if (ignored(abs)) return;
    clearTimeout(timer);
    timer = setTimeout(() => void rebuild(), opts.debounceMs ?? 120);
  });
  let fixturesWatcher: FSWatcher | undefined;
  if (opts.fixtures && existsSync(opts.fixtures) && !isInside(project.root, opts.fixtures)) {
    fixturesWatcher = watch(opts.fixtures, () => {
      clearTimeout(timer);
      timer = setTimeout(() => void rebuild(), opts.debounceMs ?? 120);
    });
  }

  log(`preview: ${url} (${rendererAvailable ? "@bathysphere/renderer" : "fake-host's built-in fallback renderer"}, 1280x800)`);
  await rebuild();

  return {
    url,
    get host() {
      return host;
    },
    get generation() {
      return generation;
    },
    get lastBuild() {
      return lastBuild;
    },
    rebuild,
    next(pred = () => true, timeoutMs = 20_000) {
      return new Promise<DevEvent>((resolve, reject) => {
        const t = setTimeout(() => reject(new Error("timed out waiting for a dev event")), timeoutMs);
        waiters.push({
          pred,
          resolve: (e) => {
            clearTimeout(t);
            resolve(e);
          },
        });
      });
    },
    async close() {
      closed = true;
      clearTimeout(timer);
      watcher.close();
      fixturesWatcher?.close();
      if (building) await building.catch(() => {});
      for (const c of sse) c.end();
      sse.clear();
      await stopHost();
      await new Promise<void>((resolve) => {
        server.closeAllConnections?.();
        server.close(() => resolve());
      });
    },
  };
}
