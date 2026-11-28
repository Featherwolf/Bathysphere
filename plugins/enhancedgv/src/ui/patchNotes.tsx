// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/** "Patch notes for this version": the installed version's section of the bundled CHANGELOG.md. */
import { host, Panel, RichText, Text, type SurfaceRef } from "@bathysphere/sdk";
import { t } from "../i18n/index.js";
import { pluginInfo } from "../model/pluginInfo.js";
import { openModal } from "./modal.js";

/**
 * The text under `## v<version>` up to the next `## ` heading. A pre-release ("0.22.0-beta.1")
 * carries the notes of the version it becomes, so its base version is tried next.
 */
export function changelogSection(changelog: string, version: string): string {
  const lines = changelog.split(/\r?\n/);
  const find = (v: string): string | undefined => {
    const start = lines.findIndex((l) => l.trimEnd() === `## v${v}`);
    if (start < 0) return undefined;
    const end = lines.findIndex((l, i) => i > start && l.startsWith("## "));
    return lines.slice(start + 1, end < 0 ? undefined : end).join("\n").trim();
  };
  const plain = version.replace(/^v/, "");
  return find(plain) ?? find(plain.split("-")[0]!) ?? "";
}

export async function openPatchNotes(parent: SurfaceRef): Promise<void> {
  const version = (await pluginInfo())?.version ?? "";
  let notes: string | undefined;
  try {
    notes = changelogSection(await host.plugin.asset.read("CHANGELOG.md"), version);
  } catch {
    notes = undefined;
  }
  await openModal(parent, () => (
    <Panel title={t("patchNotes.title", { ver: version ? `v${version}` : "" })}>
      {notes === undefined ? (
        <Text key="notes" variant="muted" text={t("patchNotes.couldntLoad")} />
      ) : notes ? (
        <RichText key="notes" format="markdown" html={notes} chunk={1320} />
      ) : (
        <Text key="notes" variant="muted" text={t("patchNotes.none")} />
      )}
    </Panel>
  ));
}
