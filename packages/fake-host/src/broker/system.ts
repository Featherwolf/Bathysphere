// SPDX-License-Identifier: MIT
/**
 * System and hardware methods (§5.3, §11): `system.info`, sensors, every knob's get/set with
 * the device's bounds (out of range is `EINVAL`, never clamped), leases (`EBUSY` naming the
 * holder), the open-surface rule, host confirms, read-back, profile rules, power conflicts, looks,
 * session environment, user units and the clipboard.
 */
import { createHash, createHmac } from "node:crypto";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import type { MethodContext, MethodImpl } from "./broker.js";
import { isLeasedKnob, KNOBS, knobPermission } from "./knobs.js";
import { PROVIDER_KNOBS } from "../fixtures.js";
import type { KnobState } from "./state.js";
import { utf8Length } from "../rules.js";

type K = keyof KnobState;

/** First 32 hex of HMAC-SHA256(key = boot UUID, message = plugin id) (§5.3 `system.info`). */
export function bootIdFor(bootUuid: string, pluginId: string): string {
  return createHmac("sha256", bootUuid.trim()).update(pluginId).digest("hex").slice(0, 32);
}

function reasonAbsent(knob: string): string {
  if ((PROVIDER_KNOBS as readonly string[]).includes(knob) || knob === "packagePower") return "provider not installed";
  if (knob === "energy") return "power-profiles-daemon is not running";
  return "steamos-manager does not serve this knob";
}

function knob<T extends K>(ctx: MethodContext, name: T): NonNullable<KnobState[T]> {
  const v = ctx.state.knobs[name];
  if (v === null || v === undefined) return ctx.fail("ENOTSUP", `${name}: ${reasonAbsent(name)}`);
  if (name === "epp" && ctx.state.device.ppdRunning) return ctx.fail("ENOTSUP", "epp: power-profiles-daemon owns EPP");
  return v as NonNullable<KnobState[T]>;
}

function holderName(ctx: MethodContext, holder: string): string {
  return holder === "self" ? ctx.host.manifest.name : holder;
}

function inRange(ctx: MethodContext, field: string, v: number, lo: number, hi: number): void {
  if (!(v >= lo && v <= hi)) ctx.fail("EINVAL", `\`${field}\` ${v} is outside ${lo}–${hi} on this device (never clamped)`);
}

function member(ctx: MethodContext, field: string, v: string, list: readonly string[]): void {
  if (!list.includes(v)) ctx.fail("EINVAL", `\`${field}\` ${JSON.stringify(v)} is not one of ${list.join(", ")}`);
}

interface ConfirmNeed {
  needed: boolean;
  text: string;
}

/**
 * The shared tail of every set: open surface, lease, confirm, write, read-back. `check` validates
 * against the device (`EINVAL`); `write` changes the state; `confirm` says whether a host
 * confirm is due.
 */
async function setKnob<T extends K>(
  ctx: MethodContext,
  name: T,
  opts: { check: (s: NonNullable<KnobState[T]>) => void; write: (s: NonNullable<KnobState[T]>) => void; confirm?: (s: NonNullable<KnobState[T]>) => ConfirmNeed; fromRule?: boolean },
): Promise<void> {
  const s = knob(ctx, name);
  if (!opts.fromRule && !ctx.host.anySurfaceOpen()) ctx.fail("EPERM", `${ctx.method} needs an open surface of the plugin`);
  opts.check(s);
  const leased = isLeasedKnob(name);
  const holder = ctx.state.leases.get(name);
  if (leased && holder !== undefined && holder !== "self") ctx.fail("EBUSY", `${name} is leased by ${holder}; move the lease in Bathysphere Home`);
  const c = opts.confirm?.(s);
  if (c?.needed && !ctx.state.confirmed.has(name)) {
    if (!ctx.host.homeSurfaceOpen()) ctx.fail("EBUSY", "confirm in Bathysphere Home: no Home or overlay surface of the plugin is open");
    const ok = await ctx.host.openDialog({ kind: "hardware", knob: name, value: undefined, text: c.text });
    if (ok !== true) ctx.fail("EPERM", `the user declined: ${c.text}`);
    ctx.state.confirmed.add(name);
  }
  if (!ctx.state.restore.has(name)) ctx.state.restore.set(name, structuredClone(s));
  const before = structuredClone(s);
  opts.write(s);
  const owner = ctx.state.readBack.get(name);
  if (owner !== undefined) {
    ctx.state.readBack.delete(name);
    Object.assign(s, before);
    ctx.fail("EBUSY", `${name} read back a different value: ${owner} changed it`);
  }
  if (leased) ctx.state.leases.set(name, "self");
}

function releaseKnob(ctx: MethodContext, name: string): void {
  if (ctx.state.leases.get(name) !== "self") return;
  ctx.state.leases.delete(name);
  const prior = ctx.state.restore.get(name);
  const cur = ctx.state.knobs[name as K];
  if (prior !== undefined && cur) Object.assign(cur, prior);
  ctx.state.restore.delete(name);
  ctx.host.hardwareChanged(name, "lease-ended");
}

const SETTERS: Record<string, (p: Record<string, unknown>, ctx: MethodContext, fromRule?: boolean) => Promise<void>> = {
  "system.tdp.set": (p, ctx) =>
    setKnob(ctx, "tdp", { check: (s) => inRange(ctx, "watts", p.watts as number, s.min, s.max), write: (s) => void (s.watts = p.watts as number) }),
  "system.gpu.set": (p, ctx) =>
    setKnob(ctx, "gpu", {
      check: (s) => {
        member(ctx, "level", p.level as string, s.levels);
        if (p.clockMhz !== undefined) {
          if (p.level !== "manual") ctx.fail("EINVAL", "`clockMhz` only with level `manual`");
          inRange(ctx, "clockMhz", p.clockMhz as number, s.min ?? 0, s.max ?? 0);
        }
      },
      write: (s) => {
        s.level = p.level as string;
        if (p.clockMhz !== undefined) s.clockMhz = p.clockMhz as number;
      },
    }),
  "system.gpu.powerProfile.set": (p, ctx) =>
    setKnob(ctx, "gpuPowerProfile", { check: (s) => member(ctx, "profile", p.profile as string, s.available), write: (s) => void (s.profile = p.profile as string) }),
  "system.profile.set": (p, ctx) =>
    setKnob(ctx, "profile", { check: (s) => member(ctx, "profile", p.profile as string, s.available), write: (s) => void (s.profile = p.profile as string) }),
  "system.cpuBoost.set": (p, ctx) => setKnob(ctx, "cpuBoost", { check: () => {}, write: (s) => void (s.enabled = p.enabled as boolean) }),
  "system.cpuGovernor.set": (p, ctx) =>
    setKnob(ctx, "governor", { check: (s) => member(ctx, "governor", p.governor as string, s.available), write: (s) => void (s.governor = p.governor as string) }),
  "system.energy.set": (p, ctx, fromRule) =>
    setKnob(ctx, "energy", {
      fromRule,
      check: (s) => member(ctx, "profile", p.profile as string, s.available),
      write: (s) => {
        s.profile = p.profile as string;
        s.held = p.profile !== "balanced";
      },
    }),
  "system.boost.set": (p, ctx, fromRule) =>
    setKnob(ctx, "boost", {
      fromRule,
      check: (s) => {
        member(ctx, "mode", p.mode as string, s.modes);
        if (p.watts !== undefined) inRange(ctx, "watts", p.watts as number, s.min, s.max);
        if (p.offsetW !== undefined) inRange(ctx, "offsetW", p.offsetW as number, 0, s.offsetMax);
      },
      write: (s) => {
        s.mode = p.mode as string;
        if (p.watts !== undefined) s.watts = p.watts as number;
        if (p.offsetW !== undefined) s.offsetW = p.offsetW as number;
        const tdp = ctx.state.knobs.tdp?.watts ?? s.min;
        s.effective = s.mode === "manual" ? s.watts : s.mode === "follow" ? Math.min(s.max, Math.max(s.min, tdp + s.offsetW)) : Math.max(s.min, tdp);
      },
    }),
  "system.epp.set": (p, ctx, fromRule) =>
    setKnob(ctx, "epp", {
      fromRule,
      check: (s) => {
        for (const [t, v] of Object.entries(p.byType as Record<string, string>)) {
          member(ctx, "byType key", t, s.types);
          member(ctx, `byType.${t}`, v, s.available);
        }
      },
      write: (s) => void Object.assign(s.byType, p.byType as Record<string, string>),
    }),
  "system.cpuLimits.set": (p, ctx, fromRule) =>
    setKnob(ctx, "cpuLimits", {
      fromRule,
      check: (s) => {
        if (p.maxPerfPct !== undefined) inRange(ctx, "maxPerfPct", p.maxPerfPct as number, s.maxPerfPctMin, 100);
        if (p.minPerfPct !== undefined) {
          if (!ctx.state.device.battery?.ac) ctx.fail("EBUSY", "`minPerfPct` only while on AC");
          inRange(ctx, "minPerfPct", p.minPerfPct as number, 0, Math.min(50, (p.maxPerfPct as number | undefined) ?? s.maxPerfPct));
        }
        for (const [t, mhz] of Object.entries((p.coreTypeMaxMhz as Record<string, number> | undefined) ?? {})) {
          const r = s.coreTypeRange[t];
          if (!r) return ctx.fail("EINVAL", `core type \`${t}\` is not one of ${Object.keys(s.coreTypeRange).join(", ")}`);
          inRange(ctx, `coreTypeMaxMhz.${t}`, mhz, r[0], r[1]);
        }
      },
      write: (s) => {
        if (p.maxPerfPct !== undefined) s.maxPerfPct = p.maxPerfPct as number;
        if (p.minPerfPct !== undefined) s.minPerfPct = p.minPerfPct as number;
        Object.assign(s.coreTypeMaxMhz, (p.coreTypeMaxMhz as Record<string, number> | undefined) ?? {});
      },
    }),
  "system.socBalance.set": (p, ctx, fromRule) =>
    setKnob(ctx, "socBalance", {
      fromRule,
      check: (s) => {
        inRange(ctx, "balance", p.balance as number, s.balanceMin, s.balanceMax);
        inRange(ctx, "offset", p.offset as number, 0, s.offsetMax);
      },
      write: (s) => {
        s.balance = p.balance as number;
        s.offset = p.offset as number;
      },
    }),
  "system.gpu.range.set": (p, ctx, fromRule) =>
    setKnob(ctx, "gpuRange", {
      fromRule,
      check: (s) => {
        const lo = p.minMhz as number;
        const hi = p.maxMhz as number;
        if (!(s.floorMhz <= lo && lo <= hi && hi <= s.ceilMhz)) ctx.fail("EINVAL", `the range must lie within ${s.floorMhz}–${s.ceilMhz} MHz (never clamped)`);
      },
      write: (s) => {
        s.minMhz = p.minMhz as number;
        s.maxMhz = p.maxMhz as number;
      },
    }),
  "system.chargeLimit.set": (p, ctx) =>
    setKnob(ctx, "chargeLimit", {
      check: (s) => inRange(ctx, "percent", p.percent as number, s.min, s.max),
      confirm: () => ({ needed: (p.percent as number) < 80, text: `Stop charging at ${String(p.percent)} %. Reset it in Bathysphere Home to charge fully again.` }),
      write: (s) => void (s.percent = p.percent as number),
    }),
  "system.chargeBehaviour.set": (p, ctx, fromRule) =>
    setKnob(ctx, "chargeBehaviour", {
      fromRule,
      check: (s) => member(ctx, "value", p.value as string, s.available),
      confirm: () => ({ needed: p.value !== "auto", text: "Pause charging while the device is awake. It charges normally again when the plugin releases it." }),
      write: (s) => void (s.value = p.value as string),
    }),
  "system.fan.set": (p, ctx, fromRule) =>
    setKnob(ctx, "fan", {
      fromRule,
      check: (s) => member(ctx, "mode", p.mode as string, s.modes),
      confirm: (s) => ({ needed: p.mode !== (s.modes.includes("auto") ? "auto" : s.modes[0]), text: `Set the fan to ${String(p.mode)}. The fan returns to Auto when it gets hot, before sleep and when the plugin stops.` }),
      write: (s) => {
        s.mode = p.mode as string;
        delete s.reverted;
      },
    }),
};

const RULE_KNOB_SETTER: Record<string, [string, (v: unknown) => Record<string, unknown>]> = {
  boost: ["system.boost.set", (v) => v as Record<string, unknown>],
  energy: ["system.energy.set", (v) => ({ profile: v })],
  epp: ["system.epp.set", (v) => ({ byType: v })],
  cpuLimits: ["system.cpuLimits.set", (v) => v as Record<string, unknown>],
  socBalance: ["system.socBalance.set", (v) => v as Record<string, unknown>],
  gpuRange: ["system.gpu.range.set", (v) => v as Record<string, unknown>],
  fan: ["system.fan.set", (v) => ({ mode: v })],
  chargeBehaviour: ["system.chargeBehaviour.set", (v) => ({ value: v })],
};

type Rule = { id: string; when: { app?: number; power?: "ac" | "battery"; batteryBelow?: number }; set: Record<string, unknown> };

function ruleMatches(ctx: MethodContext, r: Rule): boolean {
  const b = ctx.state.device.battery;
  if (r.when.app !== undefined && !ctx.state.running.includes(r.when.app)) return false;
  if (r.when.power !== undefined && (b?.ac ?? true ? "ac" : "battery") !== r.when.power) return false;
  if (r.when.batteryBelow !== undefined && !(b && b.percent < r.when.batteryBelow)) return false;
  return true;
}

/** The rule's class (§11.8): app and batteryBelow, app and power, app, batteryBelow, power, empty. */
function ruleClass(r: Rule): number {
  const { app, power, batteryBelow } = r.when;
  if (app !== undefined) return batteryBelow !== undefined ? 0 : power !== undefined ? 1 : 2;
  return batteryBelow !== undefined ? 3 : power !== undefined ? 4 : 5;
}

/**
 * The winning rule now (§11.8): the matching rule of the highest class; within a class the lowest
 * `batteryBelow`, then a rule that names `power`, then the earlier rule.
 */
function winningRule(ctx: MethodContext, rules: Rule[]): Rule | undefined {
  let best: Rule | undefined;
  const key = (r: Rule): [number, number, number] => [ruleClass(r), r.when.batteryBelow ?? Infinity, r.when.power !== undefined ? 0 : 1];
  for (const r of rules) {
    if (!ruleMatches(ctx, r)) continue;
    if (!best) {
      best = r;
      continue;
    }
    const [a, b] = [key(r), key(best)];
    if (a[0] < b[0] || (a[0] === b[0] && (a[1] < b[1] || (a[1] === b[1] && a[2] < b[2])))) best = r;
  }
  return best;
}

function getter<T extends K>(name: T): MethodImpl {
  return (_p, ctx) => structuredClone(knob(ctx, name));
}

function cubeOk(text: string): boolean {
  let size = 0;
  let data = 0;
  for (const raw of text.split(/\r?\n/)) {
    const line = raw.trim();
    if (line === "" || line.startsWith("#")) continue;
    const m = /^LUT_3D_SIZE\s+(\d+)$/.exec(line);
    if (m) {
      size = Number(m[1]);
      continue;
    }
    if (/^(TITLE|DOMAIN_MIN|DOMAIN_MAX)\b/.test(line)) continue;
    const nums = line.split(/\s+/).map(Number);
    if (nums.length !== 3 || nums.some((n) => !Number.isFinite(n))) return false;
    data++;
  }
  return size >= 2 && size <= 65 && data === size ** 3;
}

export const systemMethods: Record<string, MethodImpl> = {
  "system.info": (_p, ctx) => {
    const d = ctx.state.device;
    return {
      vendor: d.vendor,
      product: d.product,
      board: d.board,
      os: { ...d.os },
      kernel: d.kernel,
      bootId: bootIdFor(d.bootUuid, ctx.host.manifest.id),
      battery: d.battery ? { ...d.battery } : null,
      steamos: d.os.id === "steamos",
    };
  },
  "system.hardware.get": (_p, ctx) => {
    const st = ctx.state;
    const knobs = KNOBS.map((k) => {
      const value = k.name === "packagePower" ? (st.device.provider ? {} : null) : st.knobs[k.name as K];
      const available = value !== null && value !== undefined && !(k.name === "epp" && st.device.ppdRunning);
      const steamOwned = ["tdp", "gpu", "gpuPowerProfile", "profile", "cpuBoost", "chargeLimit"].includes(k.name);
      const backend = !available
        ? "none"
        : steamOwned || k.name === "governor"
          ? "steamos-manager"
          : k.name === "energy"
            ? "ppd"
            : k.name === "fan" && !st.device.provider
              ? "steamos-manager"
              : "provider";
      const holder = st.leases.get(k.name);
      const owner = steamOwned ? "steam" : !k.leased ? "none" : holder === undefined ? "none" : holder === "self" ? "self" : "other";
      const e: Record<string, unknown> = { knob: k.name, backend, available, owner, overridden: false };
      if (k.leased && holder !== undefined) e.lease = holderName(ctx, holder);
      if (st.restore.has(k.name)) e.lastReadBack = "ok";
      if (!available) e.reason = k.name === "epp" && st.device.ppdRunning ? "power-profiles-daemon owns EPP" : reasonAbsent(k.name);
      return e;
    });
    return { provider: st.device.provider ? { ...st.device.provider } : null, knobs };
  },
  "system.hardware.release": (p, ctx) => {
    const names = (p.knobs as string[] | undefined) ?? KNOBS.filter((k) => k.leased).map((k) => k.name);
    for (const n of names) releaseKnob(ctx, n);
    return {};
  },
  "system.sensors.read": (p, ctx) => {
    const s = structuredClone(ctx.state.device.sensors);
    if (!(ctx.host.granted.has("system.power.advanced") && ctx.state.device.provider)) delete s.packageW;
    if (s.gpu && !(p.gpuClocks === true && ctx.host.anySurfaceOpen())) {
      delete s.gpu.curMhz;
      delete s.gpu.actMhz;
    }
    return s;
  },
  "system.tdp.get": getter("tdp"),
  "system.gpu.get": getter("gpu"),
  "system.gpu.powerProfile.get": getter("gpuPowerProfile"),
  "system.gpu.range.get": getter("gpuRange"),
  "system.profile.get": getter("profile"),
  "system.cpuBoost.get": getter("cpuBoost"),
  "system.cpuGovernor.get": getter("governor"),
  "system.energy.get": (_p, ctx) => {
    const e = structuredClone(knob(ctx, "energy"));
    return { ...e, held: e.held ?? false };
  },
  "system.boost.get": getter("boost"),
  "system.epp.get": getter("epp"),
  "system.cpuLimits.get": getter("cpuLimits"),
  "system.socBalance.get": getter("socBalance"),
  "system.chargeLimit.get": getter("chargeLimit"),
  "system.chargeBehaviour.get": getter("chargeBehaviour"),
  "system.fan.get": getter("fan"),
  ...Object.fromEntries(Object.entries(SETTERS).map(([m, f]) => [m, async (p: Record<string, unknown>, ctx: MethodContext) => (await f(p, ctx), {})])),

  "system.profiles.get": (_p, ctx) => structuredClone(ctx.state.profiles),
  "system.profiles.set": async (p, ctx) => {
    const rules = p.rules as Rule[];
    // Every knob's permission, value and lease first; nothing is stored if one fails.
    for (const r of rules) {
      const cpu = r.set.cpuLimits as { minPerfPct?: unknown } | undefined;
      if (cpu?.minPerfPct !== undefined && r.when.power !== "ac") {
        ctx.fail("EINVAL", `rule ${r.id}: \`cpuLimits.minPerfPct\` is accepted only in a rule whose \`when.power\` is "ac"`);
      }
    }
    for (const r of rules) {
      for (const [k, v] of Object.entries(r.set)) {
        const perm = knobPermission(k);
        if (perm && !ctx.host.granted.has(perm)) ctx.fail("EPERM", `rule ${r.id}: ${k} needs permission \`${perm}\`, which is not granted`);
        const s = knob(ctx, k as K) as Record<string, unknown>;
        const holder = ctx.state.leases.get(k);
        if (holder !== undefined && holder !== "self") ctx.fail("EBUSY", `rule ${r.id}: ${k} is leased by ${holder}`);
        validateRuleValue(ctx, r.id, k, v, s);
      }
    }
    for (const r of rules) {
      for (const [k, v] of Object.entries(r.set)) {
        const confirmNeeded = (k === "fan" && v !== "auto") || (k === "chargeBehaviour" && v !== "auto");
        if (confirmNeeded && !ctx.state.confirmed.has(k)) {
          if (!ctx.host.homeSurfaceOpen()) ctx.fail("EBUSY", "confirm in Bathysphere Home: no Home or overlay surface of the plugin is open");
          const ok = await ctx.host.openDialog({ kind: "hardware", knob: k, value: v, text: `Let rule ${r.id} set ${k} to ${String(v)}.` });
          if (ok !== true) ctx.fail("EPERM", `the user declined rule ${r.id} for ${k}`);
          ctx.state.confirmed.add(k);
        }
      }
    }
    const held = new Set(rules.flatMap((r) => Object.keys(r.set)));
    for (const k of held) {
      if (!ctx.state.restore.has(k)) ctx.state.restore.set(k, structuredClone(ctx.state.knobs[k as K]));
      ctx.state.leases.set(k, "self");
    }
    const win = winningRule(ctx, rules);
    const failed: Array<{ knob: string; code: string; message: string }> = [];
    if (win) {
      for (const [k, v] of Object.entries(win.set)) {
        const [method, toParams] = RULE_KNOB_SETTER[k]!;
        try {
          await SETTERS[method]!(toParams(v), { ...ctx, method }, true);
          ctx.host.hardwareChanged(k, "rule");
        } catch (e) {
          const err = e as { code?: string; message?: string };
          failed.push({ knob: k, code: err.code ?? "EINTERNAL", message: err.message ?? String(e) });
        }
      }
    }
    ctx.state.profiles = { rules: structuredClone(rules), active: { rule: win?.id ?? null, failed } };
    return {};
  },
  "system.profiles.clear": (_p, ctx) => {
    const knobs = new Set((ctx.state.profiles.rules as Rule[]).flatMap((r) => Object.keys(r.set)));
    ctx.state.profiles = { rules: [], active: { rule: null, failed: [] } };
    for (const k of knobs) releaseKnob(ctx, k);
    return {};
  },
  "system.power.conflicts": (_p, ctx) => structuredClone(ctx.state.device.conflicts),
  "system.bluetooth.get": (_p, ctx) => structuredClone(ctx.state.bluetooth),
  "system.bluetooth.set": (p, ctx) => {
    const bt = ctx.state.bluetooth;
    if (!ctx.host.anySurfaceOpen()) return ctx.fail("EPERM", "Bluetooth changes need an open surface of the plugin");
    if (!bt.available) return ctx.fail("ENOTSUP", "no Bluetooth adapter");
    bt.powered = p.powered as boolean;
    if (!bt.powered) for (const d of bt.devices) d.connected = false;
    return {};
  },
  "system.bluetooth.connect": (p, ctx) => {
    const bt = ctx.state.bluetooth;
    if (!ctx.host.anySurfaceOpen()) return ctx.fail("EPERM", "Bluetooth changes need an open surface of the plugin");
    if (!bt.available) return ctx.fail("ENOTSUP", "no Bluetooth adapter");
    const d = bt.devices.find((x) => x.address.toLowerCase() === (p.address as string).toLowerCase());
    if (!d) return ctx.fail("EINVAL", `${String(p.address)} is not a paired device`);
    if (p.connected && !bt.powered) return ctx.fail("EBUSY", "Bluetooth is off");
    d.connected = p.connected as boolean;
    return {};
  },

  "display.look.set": (p, ctx) => {
    const look = (ctx.host.manifest.contributes?.looks ?? []).find((l) => l.id === p.id);
    if (!look) return ctx.fail("EINVAL", `\`${String(p.id)}\` is not one of the plugin's looks`);
    let text: string;
    try {
      text = readFileSync(join(ctx.state.pluginDir, look.lut), "utf8");
    } catch {
      return ctx.fail("EINVAL", `${look.lut}: the look's LUT is not in the package`);
    }
    if (!cubeOk(text)) ctx.fail("EINVAL", `${look.lut} is not a valid .cube 3D LUT (LUT_3D_SIZE 2–65 and size³ data lines)`);
    ctx.state.look = look.id;
    return {};
  },
  "display.look.clear": (_p, ctx) => {
    ctx.state.look = null;
    return {};
  },
  "session.env.read": (p, ctx) => {
    let src: Record<string, string>;
    if (p.source === "steam") {
      if (!ctx.state.clientRunning || ctx.state.env.steam === null) return ctx.fail("ENOENT", "Steam is not running");
      src = ctx.state.env.steam;
    } else src = ctx.state.env.session;
    const out: Record<string, string> = {};
    for (const name of ctx.host.manifest.envRead ?? []) {
      const v = src[name];
      if (v !== undefined && utf8Length(v) <= 4096) out[name] = v;
    }
    return out;
  },
  "systemd.user.units": (_p, ctx) =>
    (ctx.host.manifest.userUnits ?? []).map((unit) => ({ unit, ...(ctx.state.units[unit] ?? { load: "not-found", active: "inactive", file: "" }) })),
  "clipboard.write": (p, ctx) => {
    // The broker checked the 60 s lockout and consumed the user activation (§5.3).
    ctx.state.clipboard = p.text as string;
    return {};
  },
};

function validateRuleValue(ctx: MethodContext, id: string, k: string, v: unknown, s: Record<string, unknown>): void {
  const bad = (msg: string): never => ctx.fail("EINVAL", `rule ${id}: ${msg}`);
  const inR = (f: string, n: number, lo: number, hi: number) => {
    if (!(n >= lo && n <= hi)) bad(`${f} ${n} is outside ${lo}–${hi} (never clamped)`);
  };
  const r = v as Record<string, unknown>;
  switch (k) {
    case "boost":
      if (!(s.modes as string[]).includes(r.mode as string)) bad(`boost mode ${String(r.mode)} is not one of ${(s.modes as string[]).join(", ")}`);
      if (r.watts !== undefined) inR("boost.watts", r.watts as number, s.min as number, s.max as number);
      if (r.offsetW !== undefined) inR("boost.offsetW", r.offsetW as number, 0, s.offsetMax as number);
      break;
    case "energy":
      if (!(s.available as string[]).includes(v as string)) bad(`energy ${String(v)} is not one of ${(s.available as string[]).join(", ")}`);
      break;
    case "epp":
      for (const [t, x] of Object.entries(r)) {
        if (!(s.types as string[]).includes(t) || !(s.available as string[]).includes(x as string)) bad(`epp ${t}=${String(x)} is not available`);
      }
      break;
    case "cpuLimits":
      if (r.maxPerfPct !== undefined) inR("cpuLimits.maxPerfPct", r.maxPerfPct as number, s.maxPerfPctMin as number, 100);
      for (const [t, mhz] of Object.entries((r.coreTypeMaxMhz as Record<string, number> | undefined) ?? {})) {
        const range = (s.coreTypeRange as Record<string, [number, number]>)[t];
        if (!range) bad(`core type ${t} is unknown`);
        else inR(`cpuLimits.coreTypeMaxMhz.${t}`, mhz, range[0], range[1]);
      }
      break;
    case "socBalance":
      inR("socBalance.balance", r.balance as number, s.balanceMin as number, s.balanceMax as number);
      inR("socBalance.offset", r.offset as number, 0, s.offsetMax as number);
      break;
    case "gpuRange":
      if (!((s.floorMhz as number) <= (r.minMhz as number) && (r.maxMhz as number) <= (s.ceilMhz as number))) bad("gpuRange is outside the device's range");
      break;
    case "fan":
      if (!(s.modes as string[]).includes(v as string)) bad(`fan mode ${String(v)} is not one of ${(s.modes as string[]).join(", ")}`);
      break;
    case "chargeBehaviour":
      if (!(s.available as string[]).includes(v as string)) bad(`charge behaviour ${String(v)} is not available`);
      break;
  }
}

/** For tests: a stable digest of the knob state. */
export function knobDigest(state: KnobState): string {
  return createHash("sha256").update(JSON.stringify(state)).digest("hex").slice(0, 16);
}
