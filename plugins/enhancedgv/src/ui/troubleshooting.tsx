// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * Quick Access → Troubleshooting: status, the last error, "Clear cached store data" and the
 * diagnostics this plugin can see. Steam integration health (placement, navigation, codecs, the
 * sanitiser) is the host's and shows on the plugin's page in Home.
 */
import { Button, Field, host, Section, type Child, type Element } from "@bathysphere/sdk";
import { clearCache } from "../cache/disk.js";
import { t } from "../i18n/index.js";
import { lastFetchError, fetchLine } from "../model/diag.js";
import { forgetGames, peekGame, peekResolution, type Part } from "../model/games.js";
import { pluginInfo } from "../model/pluginInfo.js";
import { refKey } from "../model/types.js";
import { storeLocaleLine } from "../steam/language.js";

const mark = (p: Part<unknown>): string => (p.status === "ok" ? "✓" : p.status === "loading" ? "…" : "✗");

async function diagnostics(appid: number | undefined): Promise<Child[]> {
  const res = appid !== undefined ? peekResolution(appid) : undefined;
  const state = res?.ref ? peekGame(res.ref) : undefined;
  const layers = (await pluginInfo())?.layers;
  const layerLine = layers ? (["l0", "l1", "l2", "l3"] as const).map((l) => `${l} ${layers[l] ? "✓" : "✗"}`).join(" · ") : "—";
  return [
    <Field key="diag-language" label={t("settings.diagStoreLanguage")} value={storeLocaleLine()} />,
    <Field key="diag-fetch" label={t("settings.diagFetch")} value={fetchLine()} />,
    <Field key="diag-data" label={t("settings.diagData")} value={state ? [state.details, state.reviews, state.news, state.deck].map(mark).join("/") : "—"} />,
    <Field key="diag-layers" label={t("settings.diagLayers")} value={layerLine} />,
    <Field key="diag-source" label={t("settings.diagSource")} value={res?.ref ? refKey(res.ref) : (res?.reason ?? "—")} />,
  ];
}

export async function troubleshootingSection(appid: number | undefined): Promise<Element> {
  const error = lastFetchError();
  return (
    <Section key="troubleshooting" title={t("settings.troubleshooting")}>
      <Field key="status" label={t("settings.status")} value={error ? t("settings.statusWithError") : t("settings.statusOk")} />
      {error && <Field key="last-error" label={t("settings.lastError")} value={error} />}
      <Button
        key="clear-cache"
        icon="trash"
        label={t("settings.clearCacheButton")}
        onClick={async () => {
          let body: string;
          try {
            const n = await clearCache();
            forgetGames("all");
            body = t("settings.clearedFiles", { n });
          } catch {
            body = t("settings.clearFailed");
          }
          await host.toasts.show("EnhancedGV", body).catch(() => undefined);
        }}
      />
      <Section key="diagnostics" collapsible defaultOpen={false} title={t("settings.showDiagnostics")}>
        {await diagnostics(appid)}
      </Section>
    </Section>
  );
}
