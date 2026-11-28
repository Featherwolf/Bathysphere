// SPDX-License-Identifier: BSD-3-Clause
// Launch Env: per-game switches for an XeSS layer, written into Steam's launch options.
//
// - steam.apps.launchOptions (L2): reading works from Steam's files too; writing needs
//   Bathysphere's layer inside Steam to be on and healthy (ENOTSUP otherwise), is refused while the
//   game runs (EBUSY) and touches only the variables and argument the manifest declares. The host
//   parses and rewrites the string itself and reads it back; everything else in it stays as is.
// - Every write is confirmed by the user in a host dialog that lists the exact changes.
// - Installing the layer is a "Run this yourself" card from the manifest's `instructions`:
//   Bathysphere shows the commands with Copy buttons and never runs them.
import {
  Button,
  Callout,
  Code,
  definePlugin,
  host,
  Instructions,
  isHostError,
  Panel,
  Row,
  Section,
  Select,
  Text,
  Toggle,
  type Element,
  type LaunchOptions,
  type LaunchOptionsChange,
  type PanelContext,
} from "@bathysphere/sdk";
import { changeBetween, choiceFrom, cleared, describe, DX12, LOG_LEVELS, shown, VARS, type Choice } from "./options.js";

interface GameState {
  appid: number;
  name: string;
  isShortcut: boolean;
  options: LaunchOptions | null;
  /** Why the options could not be read. */
  readError: string | null;
  /** What the user picked; starts as what Steam has. */
  choice: Choice;
}

type Tone = "neutral" | "good" | "warn" | "bad";

let picked: number | null = null;
let game: GameState | null = null;
let status: { tone: Tone; text: string } | null = null;

async function loadGame(appid: number): Promise<GameState> {
  let name = `App ${appid}`;
  let isShortcut = false;
  try {
    const d = await host.steam.apps.details(appid);
    name = d.name;
    isShortcut = d.isShortcut;
  } catch (e) {
    if (!isHostError(e, "ENOENT")) throw e;
  }
  let options: LaunchOptions | null = null;
  let readError: string | null = null;
  if (isShortcut) readError = "Bathysphere never changes the launch options of non-Steam shortcuts.";
  else {
    try {
      options = await host.steam.apps.launchOptions.get(appid);
    } catch (e) {
      readError = `Could not read the launch options: ${String(e)}`;
    }
  }
  return { appid, name, isShortcut, options, readError, choice: options ? choiceFrom(options.managed) : cleared() };
}

/** The game this panel is about: the one the user picked, else the game on screen or running. */
async function currentGame(ctx: PanelContext): Promise<GameState | null> {
  const appid = picked ?? ctx.appid ?? null;
  if (appid === null) return null;
  if (game?.appid !== appid) {
    game = await loadGame(appid);
    status = null;
  }
  return game;
}

function errorText(e: unknown, name: string): string {
  if (isHostError(e, "EBUSY")) return `${name} is running. Quit it, then try again.`;
  if (isHostError(e, "ENOTSUP")) return "Changing launch options needs Bathysphere's Steam integration (L2), which is off or not working. Turn it on in Bathysphere Home's settings.";
  if (isHostError(e, "EPERM")) return `Bathysphere refused the change: ${(e as Error).message}`;
  if (isHostError(e, "EINVAL")) return `Steam's launch options for this game could not be changed: ${(e as Error).message}`;
  return `The change failed: ${String(e)}`;
}

/** Asks the user, then writes `change` and reads the result back. */
async function write(g: GameState, change: LaunchOptionsChange, how: { title: string; ok: string; destructive?: boolean }): Promise<void> {
  const ok = await host.ui.confirm({
    title: how.title,
    body: "Bathysphere writes these changes into Steam's launch options for this game and reads them back. Everything else in them stays as it is.",
    lines: [...describe(change), `Now: ${shown(g.options?.text || "(empty)", 190)}`],
    ok: how.ok,
    ...(how.destructive ? { destructive: true } : {}),
  });
  if (!ok) {
    status = { tone: "neutral", text: "Nothing changed." };
    return;
  }
  try {
    await host.steam.apps.launchOptions.set(g.appid, change);
  } catch (e) {
    status = { tone: "bad", text: errorText(e, g.name) };
    return;
  }
  // Read back what Steam has now (also refreshes warnings), whatever the plugin expected.
  game = await loadGame(g.appid);
  status = { tone: "good", text: "Saved. Steam starts the game with these launch options." };
}

function title(name: string): string {
  return shown(name, 40);
}

/** A select of the installed games (at most 64, a select's limit), with the current game in it. */
async function gamePicker(current: GameState | null): Promise<Element> {
  const apps = (await host.steam.apps.list({ installedOnly: true })).slice(0, 64);
  const options = apps.map((a) => ({ value: String(a.appid), label: shown(a.name, 64) }));
  if (current && !options.some((o) => o.value === String(current.appid))) {
    options.unshift({ value: String(current.appid), label: shown(current.name, 64) });
    options.length = Math.min(options.length, 64);
  }
  if (options.length === 0) return <Text key="no-games" text="No installed games." />;
  return (
    <Select
      key="game"
      label="Game"
      options={options}
      value={current ? String(current.appid) : options[0]!.value}
      onChange={(v) => {
        picked = Number(v);
      }}
    />
  );
}

export default definePlugin({
  panels: {
    main: async (ctx) => {
      if (picked === null && ctx.appid === undefined) {
        // No game on screen or running: let the user choose one.
        const apps = await host.steam.apps.list({ installedOnly: true });
        if (apps[0]) picked = apps[0].appid;
      }
      const g = await currentGame(ctx);
      const [info, running] = await Promise.all([host.plugin.info(), host.steam.apps.current()]);
      const canWrite = info.layers.l2; // L2 declared, on and healthy
      const isRunning = g !== null && running?.appid === g.appid;
      const change = g?.options ? changeBetween(choiceFrom(g.options.managed), g.choice) : null;
      const managedNow = g?.options ? changeBetween(choiceFrom(g.options.managed), cleared()) : null;
      const blocked = !canWrite || isRunning || g?.options?.warnings.includes("unparsed") === true;

      return (
        <Panel title="Launch Env">
          <Section key="game-section" title="Game">{await gamePicker(g)}</Section>
          {g === null ? null : (
            <Section key="options" title={`Launch options: ${title(g.name)}`}>
              {g.readError !== null && <Callout key="read-error" tone="bad" text={g.readError} />}
              {g.options && (
                <>
                  {g.options.text === "" ? <Text key="text" variant="muted" text="(no launch options)" /> : <Code key="text" text={shown(g.options.text, 1000)} copy={false} />}
                  {g.options.warnings.includes("unparsed") && (
                    <Callout key="unparsed" tone="bad" title="Cannot change these" text="Bathysphere cannot parse this game's launch options (unbalanced quotes, or %command% more than once). Fix them in Steam's game properties first." />
                  )}
                  {g.options.warnings.includes("fromFile") && (
                    <Callout key="from-file" tone="warn" text="Read from Steam's files while Steam runs, so this may be out of date." />
                  )}
                  {g.options.warnings.includes("wrapper") && <Text key="wrapper" variant="caption" wrap text="A wrapper command runs the game (for example gamemoderun); it is kept as it is." />}
                  {g.options.warnings.includes("tail") && <Text key="tail" variant="caption" wrap text="Something follows the game's arguments (after ; or &&); it is kept as it is." />}
                  {!canWrite && (
                    <Callout key="no-l2" tone="warn" title="Read only" text="Changing launch options needs Bathysphere's Steam integration (L2). Turn it on in Bathysphere Home's settings." />
                  )}
                  {isRunning && <Callout key="running" tone="warn" text={`${title(g.name)} is running. Quit it to change its launch options.`} />}
                  <Toggle
                    key="xess"
                    label={VARS.XESS.label}
                    description="XESS=1"
                    value={g.choice.vars.XESS === VARS.XESS.on}
                    onChange={(v) => void (g.choice.vars.XESS = v ? VARS.XESS.on : null)}
                  />
                  <Toggle
                    key="xess-fg"
                    label={VARS.XESS_FG.label}
                    description="XESS_FG=1"
                    value={g.choice.vars.XESS_FG === VARS.XESS_FG.on}
                    onChange={(v) => void (g.choice.vars.XESS_FG = v ? VARS.XESS_FG.on : null)}
                  />
                  <Select
                    key="xess-log"
                    label={VARS.XESS_LOG.label}
                    options={[...LOG_LEVELS]}
                    // A value outside the list (XESS_LOG=0 typed by hand) shows as Off.
                    value={LOG_LEVELS.some((l) => l.value === g.choice.vars.XESS_LOG) ? g.choice.vars.XESS_LOG! : "off"}
                    onChange={(v) => void (g.choice.vars.XESS_LOG = v === "off" ? null : v)}
                  />
                  <Toggle key="dx12" label="DirectX 12" description={DX12} value={g.choice.dx12} onChange={(v) => void (g.choice.dx12 = v)} />
                  <Row gap={2}>
                    <Button
                      key="apply"
                      label="Apply…"
                      variant="primary"
                      disabled={change === null || blocked}
                      onClick={() => write(g, change!, { title: `Change launch options of ${title(g.name)}?`, ok: "Change" })}
                    />
                    <Button
                      key="remove"
                      label="Remove all"
                      variant="danger"
                      disabled={managedNow === null || blocked}
                      onClick={() => write(g, managedNow!, { title: `Remove this plugin's options from ${title(g.name)}?`, ok: "Remove", destructive: true })}
                    />
                  </Row>
                </>
              )}
              {status !== null && <Callout key="status" tone={status.tone} text={status.text} />}
            </Section>
          )}
          <Section key="install" title="Install the layer">
            <Text key="install-why" wrap text="These switches do nothing until the layer is installed. Bathysphere shows the steps; it never runs them for you." />
            <Instructions id="install-layer" />
            <Instructions id="check-vulkan" />
            <Instructions id="install-vulkan-tools" />
          </Section>
        </Panel>
      );
    },
  },
});
