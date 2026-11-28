// SPDX-License-Identifier: BSD-3-Clause
// TDP Presets: hardware the way SPEC §11 allows a plugin to touch it.
//
// - The TDP is a Steam-owned knob. The plugin writes it only when the user presses a preset in
//   its open panel, one write at a time, shows the value the device reports back, and reports a
//   different value (EBUSY: Steam or another program changed it; the last writer wins).
// - Values outside the device's range are never sent (and would be refused, never clamped).
// - Per-game and charger behaviour is a set of `system.profiles` rules for the leased `energy` and
//   `boost` knobs. Bathysphere applies them itself; the plugin never writes hardware from an event,
//   a timer or a rule of its own, and its listeners only read.
// - Other power managers that would fight these settings come from the host's conflict table.
import {
  Badge,
  Button,
  Callout,
  definePlugin,
  Field,
  host,
  isHostError,
  List,
  ListItem,
  Panel,
  refresh,
  Row,
  Section,
  Select,
  Setting,
  Text,
  type BoostInfo,
  type EnergyInfo,
  type HardwareProfiles,
  type HardwareRule,
  type KnobStatus,
  type PowerConflict,
  type Settings,
  type TdpInfo,
} from "@bathysphere/sdk";
import { boostSteps, gameChoice, ruleLabel, withGameRule, withPowerRule, type GameChoice, type Power } from "./rules.js";

type Tone = "neutral" | "good" | "warn" | "bad";
type Note = { tone: Tone; text: string } | null;

interface Preset {
  id: "quiet" | "balanced" | "performance";
  label: string;
  watts: number;
}

let presets: Preset[] = [];

// What the device reports. `null` with a reason when the backend is absent (ENOTSUP).
let tdp: TdpInfo | null = null;
let tdpMissing: string | null = null;
let tdpKnob: KnobStatus | undefined;
let energy: EnergyInfo | null = null;
let energyMissing: string | null = null;
let boost: BoostInfo | null = null;
let boostMissing: string | null = null;
let profiles: HardwareProfiles = { rules: [], active: { rule: null, failed: [] } };
let conflicts: PowerConflict[] = [];
let onAc: boolean | null = null;

let tdpNote: Note = null;
let ruleNote: Note = null;
const names = new Map<number, string>();
const gameDrafts = new Map<number, GameChoice>();

// One TDP write at a time (2 per second and one in flight are the host's limits); a press that
// arrives meanwhile replaces the queued value.
let writing = false;
let queued: number | null = null;

function readPresets(s: Settings): void {
  const w = (k: string, d: number) => (typeof s[k] === "number" ? (s[k] as number) : d);
  presets = [
    { id: "quiet", label: "Quiet", watts: w("quietW", 6) },
    { id: "balanced", label: "Balanced", watts: w("balancedW", 10) },
    { id: "performance", label: "Performance", watts: w("performanceW", 15) },
  ];
}

/** Calls a getter; ENOTSUP (no backend on this device) becomes a reason instead of an error. */
async function optional<T>(get: () => Promise<T>): Promise<{ value: T | null; missing: string | null }> {
  try {
    return { value: await get(), missing: null };
  } catch (e) {
    if (isHostError(e, "ENOTSUP")) return { value: null, missing: (e as Error).message };
    return { value: null, missing: `Could not read it: ${String(e)}` };
  }
}

async function readTdp(): Promise<void> {
  const r = await optional(() => host.system.tdp.get());
  tdp = r.value;
  tdpMissing = r.missing;
}

/** Reads everything the panel shows. Reads only: nothing here writes hardware. */
async function readAll(): Promise<void> {
  const [, hw, en, bo, pr, co, info] = await Promise.all([
    readTdp(),
    optional(() => host.system.hardware.get()),
    optional(() => host.system.energy.get()),
    optional(() => host.system.boost.get()),
    optional(() => host.system.profiles.get()),
    optional(() => host.system.power.conflicts()),
    optional(() => host.system.info()),
  ]);
  tdpKnob = hw.value?.knobs.find((k) => k.knob === "tdp");
  energy = en.value;
  energyMissing = en.missing;
  boost = bo.value?.modes.includes("manual") ? bo.value : null;
  boostMissing = bo.missing ?? (bo.value ? "This device's boost control has no manual limit." : null);
  if (pr.value) profiles = pr.value;
  conflicts = co.value ?? [];
  onAc = info.value?.battery ? info.value.battery.ac : null;
}

async function setTdp(watts: number): Promise<void> {
  queued = watts;
  if (writing) return;
  writing = true;
  try {
    while (queued !== null) {
      const want = queued;
      queued = null;
      let failed = false;
      try {
        await host.system.tdp.set(want);
      } catch (e) {
        failed = true;
        if (isHostError(e, "EBUSY")) tdpNote = { tone: "warn", text: `The device kept another value: ${(e as Error).message}. Steam or another program changed it; the last writer wins.` };
        else if (isHostError(e, "EINVAL")) tdpNote = { tone: "bad", text: `${want} W is outside what this device allows. Nothing was written.` };
        else if (isHostError(e, "ERATE")) tdpNote = { tone: "warn", text: "Too many changes at once. Press the preset again." };
        else tdpNote = { tone: "bad", text: `The TDP was not changed: ${String(e)}` };
      }
      await readTdp();
      if (!failed) {
        tdpNote =
          tdp && tdp.watts === want
            ? { tone: "good", text: `Set to ${want} W; the device reports ${tdp.watts} W.` }
            : { tone: "warn", text: `Asked for ${want} W, but the device reports ${tdp ? `${tdp.watts} W` : "nothing"}.` };
      }
    }
  } finally {
    writing = false;
  }
}

// Rule changes are saved in the background, newest first: `system.profiles.set` allows one call
// per second, so a second change within a second waits and is sent then (nothing is lost).
let wantRules: HardwareRule[] | null = null;
let savingRules = false;
let ruleDone = "";

/** The rules as the user last chose them (still being saved, or as Bathysphere has them). */
const currentRules = (): HardwareRule[] => wantRules ?? profiles.rules;

const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

function setRules(next: HardwareRule[], done: string): void {
  wantRules = next;
  ruleDone = done;
  if (!savingRules) void saveRules();
}

async function saveRules(): Promise<void> {
  savingRules = true;
  try {
    for (let retries = 0; wantRules !== null; ) {
      const rules = wantRules;
      const done = ruleDone;
      try {
        await host.system.profiles.set(rules);
        ruleNote = { tone: "good", text: done };
      } catch (e) {
        if (isHostError(e, "ERATE") && retries++ < 5) {
          ruleNote = { tone: "neutral", text: "Saving…" };
          await refresh();
          await sleep(1100);
          continue;
        }
        ruleNote = isHostError(e, "EBUSY")
          ? { tone: "warn", text: `Another plugin holds this setting: ${(e as Error).message}. Move it in Bathysphere Home's Hardware page.` }
          : { tone: "bad", text: `Bathysphere refused the rules: ${String(e)}` };
      }
      if (wantRules === rules) wantRules = null; // else the user changed something meanwhile: send that
      const pr = await optional(() => host.system.profiles.get());
      if (pr.value) profiles = pr.value;
    }
  } finally {
    savingRules = false;
  }
  await refresh();
}

async function gameName(appid: number): Promise<string> {
  const known = names.get(appid);
  if (known !== undefined) return known;
  let name = `App ${appid}`;
  try {
    name = (await host.steam.apps.details(appid)).name;
  } catch (e) {
    if (!isHostError(e, "ENOENT")) throw e;
  }
  names.set(appid, name);
  return name;
}

const LEAVE = "leave";
const energyOptions = () => [{ value: LEAVE, label: "Leave as is" }, ...(energy?.available ?? []).map((p) => ({ value: p, label: p }))];

function powerSelect(power: Power, label: string) {
  const current = currentRules().find((r) => r.id === `power-${power}`)?.set.energy ?? LEAVE;
  const options = energyOptions();
  return (
    <Select
      key={`power-${power}`}
      label={label}
      options={options}
      value={options.some((o) => o.value === current) ? current : LEAVE}
      onChange={(v) =>
        setRules(withPowerRule(currentRules(), power, v === LEAVE ? null : v), v === LEAVE ? `${label}: no rule.` : `${label}: energy mode ${v}.`)
      }
    />
  );
}

function gameSection(appid: number, name: string) {
  const saved = gameChoice(currentRules(), appid);
  const draft = gameDrafts.get(appid) ?? saved ?? { energy: null, boostW: null };
  const changed = JSON.stringify(draft) !== JSON.stringify(saved ?? { energy: null, boostW: null });
  const eOptions = energyOptions();
  const bOptions = boost ? [{ value: LEAVE, label: "Leave as is" }, ...boostSteps(boost.min, boost.max).map((w) => ({ value: String(w), label: `${w} W` }))] : [];
  const setDraft = (d: GameChoice) => void gameDrafts.set(appid, d);
  return (
    <Section key="game" title={`While ${name} runs`} subtitle="Bathysphere applies this when the game starts and undoes it when it stops, also while this plugin is closed.">
      {energy ? (
        <Select
          key="game-energy"
          label="Energy mode"
          options={eOptions}
          value={eOptions.some((o) => o.value === draft.energy) ? draft.energy! : LEAVE}
          onChange={(v) => setDraft({ ...draft, energy: v === LEAVE ? null : v })}
        />
      ) : (
        <Text key="game-energy-missing" variant="caption" wrap text={`Energy mode: not on this device (${energyMissing ?? "unknown"}).`} />
      )}
      {boost ? (
        <Select
          key="game-boost"
          label="Boost limit"
          options={bOptions}
          value={bOptions.some((o) => o.value === String(draft.boostW)) ? String(draft.boostW) : LEAVE}
          onChange={(v) => setDraft({ ...draft, boostW: v === LEAVE ? null : Number(v) })}
        />
      ) : (
        <Text key="game-boost-missing" variant="caption" wrap text={`Boost limit: not on this device (${boostMissing ?? "unknown"}).`} />
      )}
      <Text key="game-precedence" variant="caption" wrap text="While the game runs, its rule wins over the charger rules, and what it leaves out goes back to the default." />
      <Row gap={2}>
        <Button
          key="game-save"
          label="Save rule"
          variant="primary"
          disabled={!changed || (draft.energy === null && draft.boostW === null)}
          onClick={() => {
            setRules(withGameRule(currentRules(), appid, draft), `Saved the rule for ${name}.`);
            gameDrafts.delete(appid);
          }}
        />
        <Button
          key="game-remove"
          label="Remove rule"
          disabled={saved === null}
          onClick={() => {
            setRules(withGameRule(currentRules(), appid, null), `Removed the rule for ${name}.`);
            gameDrafts.delete(appid);
          }}
        />
      </Row>
    </Section>
  );
}

function conflictItem(c: PowerConflict) {
  const tone: Tone = !c.active ? "neutral" : c.kind === "blocks" ? "bad" : "warn";
  return (
    <ListItem
      key={`conflict-${c.id}`}
      label={c.name}
      description={c.how}
      tone={tone}
      icon={c.active ? "warning" : "info"}
      trailing={c.active ? "Running" : "Installed"}
      details={{ title: c.name, body: c.how, lines: [c.kind === "blocks" ? "Would fight power limits" : "Changes the CPU energy policy", ...(c.unit ? [`Unit: ${c.unit}`] : [])] }}
    />
  );
}

export default definePlugin({
  async activate({ settings }) {
    readPresets(settings);
    await readAll();
    // Listeners only read and redraw. Never write hardware from an event.
    host.events.on("hardware.changed", async () => {
      await readAll();
      await refresh();
    });
    host.events.on("power.ac", async ({ online }) => {
      onAc = online;
      const pr = await optional(() => host.system.profiles.get());
      if (pr.value) profiles = pr.value;
      await refresh();
    });
  },

  onSettingsChanged({ settings }) {
    readPresets(settings);
  },

  panels: {
    main: async (ctx) => {
      const name = ctx.appid !== undefined ? await gameName(ctx.appid) : null;
      const outside = tdp ? presets.filter((p) => p.watts < tdp!.min || p.watts > tdp!.max) : [];
      const active = profiles.active;
      return (
        <Panel title="TDP Presets">
          <Section key="tdp" title="TDP now" subtitle="Steam owns this setting: a preset sets it once, and Steam's own slider may change it again.">
            {tdp ? (
              <>
                <Row key="tdp-row" gap={2} align="center" wrap>
                  <Text key="tdp-value" variant="heading" text="{} W" number={tdp.watts} />
                  <Text key="tdp-range" variant="muted" text={`of ${tdp.min}–${tdp.max} W`} />
                  {tdp.capped === "battery" && tdp.effective !== undefined && (
                    <Badge key="capped" tone="warn" icon="battery">{`${tdp.effective} W on battery`}</Badge>
                  )}
                </Row>
                <Row key="presets" gap={2} wrap>
                  {presets.map((p) => {
                    const off = p.watts < tdp!.min || p.watts > tdp!.max;
                    return (
                      <Button
                        key={`preset-${p.id}`}
                        label={`${p.label} ${p.watts} W`}
                        variant={tdp!.watts === p.watts ? "primary" : "secondary"}
                        disabled={off}
                        onClick={() => setTdp(p.watts)}
                      />
                    );
                  })}
                </Row>
                {outside.length > 0 && (
                  <Text
                    key="tdp-outside"
                    variant="caption"
                    wrap
                    text={`This device allows ${tdp.min}–${tdp.max} W, so ${outside.map((p) => p.label).join(" and ")} is off. Bathysphere never clamps a value; change the preset in the settings below.`}
                  />
                )}
                {tdpNote && <Callout key="tdp-note" tone={tdpNote.tone} text={tdpNote.text} />}
                {tdpKnob && <Field key="tdp-backend" label="Controlled through" value={tdpKnob.backend} />}
                {tdpKnob?.lastReadBack && <Field key="tdp-readback" label="Last read-back" value={tdpKnob.lastReadBack === "ok" ? "Matched" : "Different value"} />}
              </>
            ) : (
              <Callout key="tdp-missing" tone="neutral" title="No TDP control" text={tdpMissing ?? "This device does not report a TDP."} />
            )}
          </Section>

          {ctx.appid !== undefined && name !== null ? (
            gameSection(ctx.appid, name)
          ) : (
            <Section key="game" title="Per-game rule">
              <Text key="game-hint" wrap text="Open a game's page or start a game to give it a rule." />
            </Section>
          )}

          <Section key="power" title="Charger rules" subtitle="Bathysphere switches these when the charger is plugged in or out.">
            {energy ? (
              <>
                {powerSelect("battery", "On battery")}
                {powerSelect("ac", "On AC power")}
              </>
            ) : (
              <Text key="power-missing" variant="caption" wrap text={`Energy modes are not available here (${energyMissing ?? "unknown"}).`} />
            )}
            <Field key="power-source" label="Power now" value={onAc === null ? "No battery" : onAc ? "AC power" : "Battery"} />
            <Field key="rule-active" label="Rule in effect" value={ruleLabel(active.rule, (a) => names.get(a) ?? `App ${a}`)} />
            {active.failed.length > 0 && (
              <Callout key="rule-failed" tone="bad" title="Not applied" text={active.failed.map((f) => `${f.knob}: ${f.message}`).join("\n")} />
            )}
            {ruleNote && <Callout key="rule-note" tone={ruleNote.tone} text={ruleNote.text} />}
          </Section>

          <Section key="conflicts" title="Other power managers">
            {conflicts.length === 0 ? (
              <Text key="no-conflicts" tone="good" icon="check" text="None found." />
            ) : (
              <List key="conflict-list">{conflicts.map(conflictItem)}</List>
            )}
          </Section>

          <Section key="settings" title="Presets" collapsible defaultOpen={false}>
            <Setting key="quietW" />
            <Setting key="balancedW" />
            <Setting key="performanceW" />
          </Section>
        </Panel>
      );
    },
  },
});
