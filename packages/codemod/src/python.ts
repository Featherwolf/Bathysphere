// SPDX-License-Identifier: MIT
/**
 * Reads a Decky plugin's Python backend (main.py) to say what each frontend-callable method did and
 * where that work goes in Bathysphere: the plugin itself (TypeScript in the sandbox, with broker
 * methods), the user (contributes.instructions for admin commands, SPEC §3.2), or a Hw1 provider
 * (privileged hardware work, SPEC §11). Python backends never run in Bathysphere.
 *
 * This is a line-based reading of Python (indentation, `def`, string literals), not a parser: it is
 * good at the shapes Decky backends have and says so when it is unsure.
 */

export type Destination = "plugin" | "storage" | "broker" | "provider" | "instructions" | "remove";

export interface PyMethod {
  name: string;
  params: string[];
  line: number;
  async: boolean;
  /** What the body does: `runs commands`, `files`, `network`, `settings`, `sysfs`, … */
  tags: string[];
  commands: string[];
  paths: string[];
  urls: string[];
  emits: string[];
  destination: Destination;
  suggestion: string;
  /** A storage-backed implementation, when the method only reads or writes one setting. */
  storage?: { kind: "get" | "set"; keyParam?: string; key?: string; valueParam?: string; defaultParam?: string };
}

export interface PythonReport {
  found: boolean;
  /** `class Plugin` exists. */
  pluginClass: boolean;
  methods: PyMethod[];
  /** `_main`, `_unload`, `_uninstall`, `_migration`. */
  lifecycle: Array<{ name: string; line: number; tags: string[] }>;
  imports: string[];
  /** `decky.emit("event")` names anywhere. */
  emits: string[];
  /** https/http URLs anywhere in main.py. */
  urls: string[];
}

const LIFECYCLE = new Set(["_main", "_unload", "_uninstall", "_migration"]);

interface Block {
  name: string;
  indent: number;
  line: number;
  async: boolean;
  params: string[];
  body: string;
}

function indentOf(line: string): number {
  let n = 0;
  for (const ch of line) {
    if (ch === " ") n++;
    else if (ch === "\t") n += 4;
    else break;
  }
  return n;
}

/** Every `def` with its body (until a line indented at or below it). */
function defs(lines: string[], from = 0, to = lines.length): Block[] {
  const out: Block[] = [];
  for (let i = from; i < to; i++) {
    const m = /^(\s*)(async\s+)?def\s+([A-Za-z_][A-Za-z0-9_]*)\s*\(/.exec(lines[i]!);
    if (!m) continue;
    const indent = indentOf(m[1]!);
    // The signature may span lines.
    let sig = lines[i]!.slice(lines[i]!.indexOf("(") + 1);
    let j = i;
    while (!/\)\s*(->[^:]*)?:\s*(#.*)?$/.test(sig) && j + 1 < to && j - i < 40) {
      j++;
      sig += ` ${lines[j]!.trim()}`;
    }
    const close = sig.lastIndexOf(")");
    const params = splitParams(close >= 0 ? sig.slice(0, close) : sig);
    let k = j + 1;
    for (; k < to; k++) {
      const l = lines[k]!;
      if (l.trim() === "" || /^\s*#/.test(l)) continue;
      if (indentOf(l) <= indent) break;
    }
    out.push({ name: m[3]!, indent, line: i + 1, async: !!m[2], params, body: lines.slice(j + 1, k).join("\n") });
  }
  return out;
}

function splitParams(s: string): string[] {
  const out: string[] = [];
  let depth = 0;
  let cur = "";
  for (const ch of s) {
    if ("([{".includes(ch)) depth++;
    if (")]}".includes(ch)) depth--;
    if (ch === "," && depth === 0) {
      out.push(cur);
      cur = "";
    } else cur += ch;
  }
  if (cur.trim()) out.push(cur);
  return out
    .map((p) => p.trim().replace(/^\*+/, "").split(/[:=]/)[0]!.trim())
    .filter((p) => p && p !== "self" && p !== "cls" && p !== "/" && p !== "*");
}

const PRIVILEGED_COMMANDS = new Set([
  "systemctl", "nmcli", "mount", "umount", "modprobe", "rmmod", "insmod", "sysctl", "pacman", "rpm-ostree", "steamos-readonly",
  "frzr", "ujust", "flatpak", "ip", "iptables", "nft", "wg", "wg-quick", "openvpn", "resolvectl", "hostnamectl", "timedatectl",
  "chmod", "chown", "setcap", "grub-mkconfig", "update-grub", "mkinitcpio", "dracut", "efibootmgr", "ryzenadj", "fwupdmgr",
  "cpupower", "tuned-adm", "powerprofilesctl", "rfkill", "bluetoothctl", "iw", "ethtool", "sudo", "pkexec", "su",
]);

const TAGS: ReadonlyArray<readonly [string, RegExp]> = [
  ["runs commands", /\bsubprocess\b|create_subprocess_(exec|shell)|os\.system\(|os\.popen\(|\bPopen\(|check_output\(|check_call\(|\bshutil\.which\(/],
  ["network", /\brequests\.|\burllib\b|\baiohttp\b|http\.client|\bhttpx\b|urlopen\(|\bsocket\.|websocket/],
  ["settings", /SettingsManager|\.getSetting\(|\.setSetting\(|settings\.commit\(|DECKY_PLUGIN_SETTINGS_DIR|DECKY_SETTINGS_DIR/],
  ["plugin data", /DECKY_PLUGIN_RUNTIME_DIR|DECKY_RUNTIME_DIR|DECKY_PLUGIN_DIR|DECKY_PLUGIN_LOG_DIR|DECKY_LOG_DIR|DECKY_HOME/],
  ["files", /\bopen\(|os\.(remove|unlink|rename|replace|makedirs|mkdir|listdir|walk|scandir|stat|chmod|path\.)|\bshutil\.(copy|move|rmtree)|\bpathlib\b|\bPath\(/],
  ["sysfs", /["']\/sys\//],
  ["procfs", /["']\/proc\//],
  ["system config", /["']\/etc\//],
  ["Steam files", /steamapps|libraryfolders\.vdf|compatdata|shadercache|localconfig\.vdf|shortcuts\.vdf|appmanifest_|loginusers\.vdf|userdata\//],
  ["D-Bus", /\bdbus\b|dbus_next|jeepney|\bgdbus\b|\bbusctl\b|\bsdbus\b/],
  ["gamescope", /gamescope|xprop|GAMESCOPE/],
  ["emits events", /decky\.emit\(|\.emit\(\s*["']/],
  ["timers", /asyncio\.sleep\(|time\.sleep\(|create_task\(|ensure_future\(/],
  ["user home", /DECKY_USER_HOME|expanduser\(|~\/|\/home\/deck|os\.environ\[["']HOME["']\]/],
];

function stringLiterals(body: string): string[] {
  return [...body.matchAll(/(?:[rbfuRBFU]{0,2})(["'])((?:\\.|(?!\1).)*)\1/g)].map((m) => m[2]!);
}

function commandsOf(body: string): string[] {
  const out = new Set<string>();
  for (const m of body.matchAll(/(?:create_subprocess_exec|create_subprocess_shell|Popen|\brun|check_output|check_call|\bcall|os\.system|os\.popen|shell)\(\s*\[?\s*[rf]?["']([^"'\s]+)/g)) {
    const cmd = m[1]!.split("/").pop()!;
    if (cmd && !/^-/.test(cmd)) out.add(cmd);
  }
  return [...out];
}

function classify(tags: string[], commands: string[], paths: string[], root: boolean): { destination: Destination; suggestion: string } {
  const t = new Set(tags);
  const privileged = root || commands.some((c) => PRIVILEGED_COMMANDS.has(c)) || paths.some((p) => /^\/(sys|etc|usr|var|boot|dev)\//.test(p) && !/^\/sys\/class\/(power_supply|hwmon)/.test(p));
  const hardware = paths.some((p) => /^\/sys\/(class\/(power_supply|hwmon|drm|backlight|thermal|powercap)|devices\/system\/cpu|firmware\/acpi|module\/)/.test(p)) || commands.some((c) => ["ryzenadj", "cpupower", "powerprofilesctl", "tuned-adm"].includes(c));
  if (t.has("runs commands") || t.has("D-Bus")) {
    if (hardware) {
      return { destination: "provider", suggestion: "Hardware control: use the broker's system.* methods (SPEC §5.3; TDP, GPU, governor, EPP, fan, charge limit, …). Anything they do not offer needs a Hw1 provider (SPEC §11): a system package that runs as its own non-root user, never plugin code." };
    }
    if (privileged) {
      return { destination: "instructions", suggestion: `Runs ${commands.length ? commands.join(", ") : "commands"}${root ? " as root" : ""}. Plugins cannot run programs, and nothing in Bathysphere runs as root (SPEC §1). Offer it as contributes.instructions (commands the user runs, with an Administrator banner, SPEC §3.2), or as a Hw1 provider for device settings (SPEC §11).` };
    }
    return { destination: "instructions", suggestion: `Runs ${commands.length ? commands.join(", ") : "commands"}. Plugins cannot start programs (the sandbox has no exec): port the logic to TypeScript, or show the command as contributes.instructions (SPEC §3.2).` };
  }
  if (t.has("sysfs") || t.has("procfs") || t.has("system config")) {
    if (hardware) return { destination: "broker", suggestion: "Reads or writes hardware state: use system.info, system.sensors.read and the system.* knobs (SPEC §5.3, §11); world-readable files can also be declared in manifest systemRead (fs.system.read)." };
    return { destination: "broker", suggestion: "Reads system files: declare the exact paths in manifest systemRead and read them with host.fs.system.read (read-only, world-readable files only; SPEC §3.2)." };
  }
  if (t.has("Steam files")) return { destination: "broker", suggestion: "Steam data: host.steam.apps.list/details, host.steam.gamefiles.* (read-only, the app's install dir and prefix), host.steam.user.current (SPEC §5.3)." };
  if (t.has("network")) return { destination: "plugin", suggestion: "Network: port it to TypeScript with host.net.fetch (https only; add the hosts to manifest network, SPEC §5.4)." };
  if (t.has("settings") && tags.every((x) => ["settings", "files", "plugin data"].includes(x))) return { destination: "storage", suggestion: "Settings: host.storage (JSON values, permission storage), or manifest settings that the host draws (SPEC §3.2)." };
  if (t.has("files") || t.has("plugin data") || t.has("user home")) return { destination: "plugin", suggestion: "Files: the plugin's own files/ directory (host.fs, permission files.plugin), declared home files (homeRead, fs.home.read, read-only) or host.storage." };
  if (t.has("gamescope")) return { destination: "broker", suggestion: "Display: looks (LUTs) through display.look.set (SPEC §5.3); other gamescope controls are not available to plugins." };
  if (t.has("emits events") || t.has("timers")) return { destination: "plugin", suggestion: "Background work and events: setTimeout/setInterval in the plugin and host events (SPEC §5.2); call refresh() to redraw." };
  return { destination: "plugin", suggestion: "Pure logic: port it to TypeScript in the plugin (no permission needed)." };
}

function storageShape(m: Block): PyMethod["storage"] {
  const body = m.body.replace(/#.*$/gm, "").trim();
  const lines = body.split("\n").map((l) => l.trim()).filter(Boolean);
  if (lines.length > 4) return undefined;
  const get = /\.getSetting\(\s*([A-Za-z_]\w*|["'][^"']+["'])\s*(?:,\s*([A-Za-z_]\w*|[^)]+))?\)/.exec(body);
  const set = /\.setSetting\(\s*([A-Za-z_]\w*|["'][^"']+["'])\s*,\s*([A-Za-z_]\w*)\s*\)/.exec(body);
  const keyOf = (k: string): { keyParam?: string; key?: string } => (/^["']/.test(k) ? { key: k.slice(1, -1) } : m.params.includes(k) ? { keyParam: k } : {});
  if (set && !get) {
    const k = keyOf(set[1]!);
    if ((k.key || k.keyParam) && m.params.includes(set[2]!)) return { kind: "set", ...k, valueParam: set[2]! };
  }
  if (get && !set && /\breturn\b/.test(body)) {
    const k = keyOf(get[1]!);
    if (k.key || k.keyParam) return { kind: "get", ...k, ...(get[2] && m.params.includes(get[2].trim()) ? { defaultParam: get[2].trim() } : {}) };
  }
  return undefined;
}

type Facts = { tags: Set<string>; commands: Set<string>; paths: Set<string>; urls: Set<string> };

/**
 * Tags, commands, paths and URLs of a helper module (py_modules/…), with the local modules it imports
 * (two levels), for the methods that call into it.
 */
function moduleFacts(name: string, modules: ReadonlyMap<string, string>, depth = 0, seen = new Set<string>()): Facts {
  const out: Facts = { tags: new Set(), commands: new Set(), paths: new Set(), urls: new Set() };
  const text = modules.get(name);
  if (text === undefined || seen.has(name)) return out;
  seen.add(name);
  for (const [t, re] of TAGS) if (t !== "emits events" && re.test(text)) out.tags.add(t);
  const lits = stringLiterals(text);
  commandsOf(text).forEach((c) => out.commands.add(c));
  lits.filter((s) => /^\/(sys|proc|etc|usr|var|run|boot|dev|opt)\//.test(s)).forEach((p) => out.paths.add(p));
  lits.filter((s) => /^https?:\/\//.test(s)).forEach((u) => out.urls.add(u));
  if (depth < 2) {
    const imported = new Set<string>();
    for (const m of text.matchAll(/^[ \t]*from[ \t]+[\w.]*[ \t]+import[ \t]+(?:\(([\w\s,]+)\)|([\w \t,]+))/gm)) (m[1] ?? m[2]!).split(",").forEach((x) => imported.add(x.trim().split(/\s+/)[0]!));
    for (const m of text.matchAll(/^[ \t]*import[ \t]+([\w., \t]+)/gm)) m[1]!.split(",").forEach((x) => imported.add(x.trim().split(/[\s.]/).pop()!));
    for (const m of imported) {
      if (!modules.has(m)) continue;
      const sub = moduleFacts(m, modules, depth + 1, seen);
      sub.tags.forEach((t) => out.tags.add(t));
      sub.commands.forEach((x) => out.commands.add(x));
      sub.paths.forEach((x) => out.paths.add(x));
      sub.urls.forEach((x) => out.urls.add(x));
    }
  }
  return out;
}

/**
 * @param modules Python modules the backend can import (py_modules/ and other backend files), by
 *   module name (file name without .py): a method that names one (`jobs.start(…)`, `_mod("power")`)
 *   gets that module's tags.
 */
export function analyzePython(text: string | undefined, root = false, modules: ReadonlyMap<string, string> = new Map()): PythonReport {
  if (text === undefined) return { found: false, pluginClass: false, methods: [], lifecycle: [], imports: [], emits: [], urls: [] };
  const lines = text.split(/\r?\n/);
  const imports = [...new Set([...text.matchAll(/^\s*(?:from\s+([\w.]+)\s+import|import\s+([\w., ]+))/gm)].flatMap((m) => (m[1] ? [m[1]] : m[2]!.split(",").map((s) => s.trim().split(/\s+/)[0]!))))].sort();
  const emits = [...new Set([...text.matchAll(/\.emit\(\s*["']([^"']+)["']/g)].map((m) => m[1]!))].sort();
  const urls = [...new Set([...text.matchAll(/\bhttps?:\/\/[A-Za-z0-9.-]+(?::\d+)?[^\s"'<>)]*/g)].map((m) => m[0]))].sort();
  const classLine = lines.findIndex((l) => /^class\s+Plugin\b/.test(l));
  const all = defs(lines);
  const topLevel = new Map(all.filter((d) => d.indent === 0).map((d) => [d.name, d]));
  let methods: Block[] = [];
  if (classLine >= 0) {
    let end = lines.length;
    for (let i = classLine + 1; i < lines.length; i++) {
      const l = lines[i]!;
      if (l.trim() !== "" && !/^\s*#/.test(l) && indentOf(l) === 0) {
        end = i;
        break;
      }
    }
    const inner = defs(lines, classLine + 1, end);
    const methodIndent = Math.min(...inner.map((d) => d.indent));
    methods = inner.filter((d) => d.indent === methodIndent);
  }
  const classHelpers = new Map(methods.map((m) => [m.name, m]));
  const moduleCache = new Map<string, Facts>();
  const tagsOf = (b: Block, depth = 0): { tags: Set<string>; commands: Set<string>; paths: Set<string>; urls: Set<string>; emits: Set<string> } => {
    const tags = new Set<string>();
    for (const [t, re] of TAGS) if (re.test(b.body)) tags.add(t);
    const lits = stringLiterals(b.body);
    const res = {
      tags,
      commands: new Set(commandsOf(b.body)),
      paths: new Set(lits.filter((s) => /^\/(sys|proc|etc|usr|var|run|home|tmp|dev|opt|boot)\//.test(s) || /^~\//.test(s))),
      urls: new Set(lits.filter((s) => /^https?:\/\//.test(s))),
      emits: new Set([...b.body.matchAll(/\.emit\(\s*["']([^"']+)["']/g)].map((m) => m[1]!)),
    };
    if (modules.size) {
      const names = new Set<string>([...lits, ...[...b.body.matchAll(/\b([A-Za-z_]\w*)\s*\./g)].map((m) => m[1]!)]);
      for (const n of names) {
        const facts = moduleCache.get(n) ?? (modules.has(n) ? moduleFacts(n, modules) : undefined);
        if (!facts) continue;
        moduleCache.set(n, facts);
        facts.tags.forEach((t) => res.tags.add(t));
        facts.commands.forEach((x) => res.commands.add(x));
        facts.paths.forEach((x) => res.paths.add(x));
        facts.urls.forEach((x) => res.urls.add(x));
      }
    }
    if (depth < 2) {
      // One or two levels of helpers: self._helper(...) and module functions.
      for (const m of b.body.matchAll(/(?:self\.|cls\.)([A-Za-z_]\w*)|\b([A-Za-z_]\w*)\s*\(/g)) {
        const helper = (m[1] !== undefined ? classHelpers.get(m[1]) : topLevel.get(m[2]!)) ?? undefined;
        if (!helper || helper === b) continue;
        const sub = tagsOf(helper, depth + 1);
        sub.tags.forEach((t) => res.tags.add(t));
        sub.commands.forEach((x) => res.commands.add(x));
        sub.paths.forEach((x) => res.paths.add(x));
        sub.urls.forEach((x) => res.urls.add(x));
        sub.emits.forEach((x) => res.emits.add(x));
      }
    }
    return res;
  };
  const out: PyMethod[] = [];
  const lifecycle: PythonReport["lifecycle"] = [];
  for (const m of methods) {
    const t = tagsOf(m);
    const tags = [...t.tags].sort();
    if (LIFECYCLE.has(m.name)) {
      lifecycle.push({ name: m.name, line: m.line, tags });
      continue;
    }
    if (m.name.startsWith("_")) continue;
    const commands = [...t.commands].sort();
    const paths = [...t.paths].sort();
    const { destination, suggestion } = classify(tags, commands, paths, root);
    const storage = destination === "storage" || (tags.length === 1 && tags[0] === "settings") ? storageShape(m) : undefined;
    out.push({
      name: m.name,
      params: m.params,
      line: m.line,
      async: m.async,
      tags,
      commands,
      paths,
      urls: [...t.urls].sort(),
      emits: [...t.emits].sort(),
      destination: storage ? "storage" : destination,
      suggestion,
      ...(storage ? { storage } : {}),
    });
  }
  return { found: true, pluginClass: classLine >= 0, methods: out, lifecycle, imports, emits, urls };
}
