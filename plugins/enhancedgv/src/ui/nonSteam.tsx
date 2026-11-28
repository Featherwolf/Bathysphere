// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * Quick Access → Non-Steam games: the "Look up emulated games" toggle (a host-drawn setting; inside
 * Steam it reads "Change this in Bathysphere Home"), and while it is on: where artwork comes from,
 * the artwork test, the user's own IGDB account and a Hasheous application key. Secret fields are
 * drawn only outside Steam; the secrets typed are cleared after saving and never shown again. The
 * saved Client ID stays in its field (it is not secret), so a new secret needs no retyped ID.
 */
import { Button, Callout, Field, List, ListItem, Section, Setting, Text, TextField, type Child, type Element } from "@bathysphere/sdk";
import { deleteKind } from "../cache/disk.js";
import { t } from "../i18n/index.js";
import { forgetGames, forgetResolution } from "../model/games.js";
import { nonSteamSourcesOn } from "../model/settings.js";
import { notifyAll } from "../model/views.js";
import { runArtworkTest, type TestStep } from "../nonsteam/artworkTest.js";
import {
  credentialPresence,
  HASHEOUS_KEY_RE,
  igdbClientIdSaved,
  removeHasheousKey,
  removeIgdbCredentials,
  saveHasheousKey,
  saveIgdbCredentials,
} from "../nonsteam/credentials.js";
import { Lru } from "../util/lru.js";

interface FormState {
  clientId: string;
  /** The user typed a Client ID: the field holds theirs, not the saved one. */
  clientIdEdited: boolean;
  secret: string;
  key: string;
  note: string;
  testing: boolean;
  steps: TestStep[] | undefined;
}

const forms = new Lru<string, FormState>(8);

function formFor(viewId: string): FormState {
  let f = forms.get(viewId);
  if (!f) {
    f = { clientId: "", clientIdEdited: false, secret: "", key: "", note: "", testing: false, steps: undefined };
    forms.set(viewId, f);
  }
  return f;
}

/** Keys changed: non-Steam games are matched and enriched again, without IGDB data fetched with the old keys. */
async function afterKeysChange(dropIgdbData: boolean): Promise<void> {
  if (dropIgdbData) await deleteKind("igdb");
  forgetResolution();
  forgetGames("providers");
  notifyAll();
}

function artworkSource(): string {
  const p = credentialPresence();
  if (p.hasheousKey) return p.igdb ? t("settings.sourceHasheousAppThenYours") : t("settings.sourceHasheousApp");
  return p.igdb ? t("settings.sourceYourIgdb") : t("settings.sourceHasheous");
}

function igdbAccount(f: FormState): Element {
  const p = credentialPresence();
  const hint = p.igdb ? t("settings.igdbHintSaved") : p.hasheousKey ? t("settings.igdbHintAppKey") : t("settings.igdbHintNone");
  if (!f.clientIdEdited) f.clientId = igdbClientIdSaved();
  return (
    <Section key="igdb" collapsible defaultOpen={false} title={p.igdb ? t("settings.igdbAccountSaved") : t("settings.useOwnIgdbAccount")}>
      <Callout key="igdb-hint" text={hint} />
      <TextField
        key="igdb-id"
        label={t("settings.igdbClientId")}
        value={f.clientId}
        onChange={(v) => {
          f.clientId = v;
          f.clientIdEdited = true;
        }}
      />
      <TextField key="igdb-secret" secret label={t("settings.igdbClientSecret")} placeholder={t("settings.igdbClientSecretDesc")} value={f.secret} onChange={(v) => void (f.secret = v)} />
      <Button
        key="igdb-save"
        label={t("settings.saveCredentials")}
        disabled={!f.clientId.trim() || !f.secret.trim()}
        onClick={async () => {
          try {
            await saveIgdbCredentials(f.clientId.trim(), f.secret.trim());
            f.clientIdEdited = false;
            f.secret = "";
            f.note = t("settings.credentialsSaved");
            await afterKeysChange(false);
          } catch (e) {
            f.note = t("settings.couldNotSave", { error: e instanceof Error ? e.message : String(e) });
          }
        }}
      />
      {p.igdbAny && (
        <Button
          key="igdb-remove"
          variant="danger"
          label={t("settings.removeCredentials")}
          onClick={async () => {
            f.clientIdEdited = false;
            f.secret = "";
            try {
              await removeIgdbCredentials();
              await afterKeysChange(true);
              f.note = t("settings.credentialsErased");
            } catch (e) {
              f.note = t("settings.couldNotEraseCredentials", { error: e instanceof Error ? e.message : String(e) });
            }
          }}
        />
      )}
    </Section>
  );
}

function hasheousKeySection(f: FormState): Element {
  const saved = credentialPresence().hasheousKey;
  return (
    <Section key="hasheous-key" collapsible defaultOpen={false} title={saved ? t("hasheousKey.titleSaved") : t("hasheousKey.title")}>
      <Callout key="hasheous-key-hint" text={t("hasheousKey.hint")} />
      <TextField key="hasheous-key-input" secret label={t("hasheousKey.label")} value={f.key} onChange={(v) => void (f.key = v)} />
      <Button
        key="hasheous-key-save"
        label={t("hasheousKey.save")}
        disabled={!f.key.trim()}
        onClick={async () => {
          const key = f.key.trim();
          if (!HASHEOUS_KEY_RE.test(key)) {
            f.note = t("hasheousKey.invalid");
            return;
          }
          try {
            await saveHasheousKey(key);
            f.key = "";
            f.note = t("hasheousKey.saved");
            await afterKeysChange(false);
          } catch (e) {
            f.note = t("settings.couldNotSave", { error: e instanceof Error ? e.message : String(e) });
          }
        }}
      />
      {saved && (
        <Button
          key="hasheous-key-remove"
          variant="danger"
          label={t("hasheousKey.remove")}
          onClick={async () => {
            f.key = "";
            // Never claim an erase that did not happen; the IGDB data it fetched goes only with it.
            try {
              await removeHasheousKey();
            } catch (e) {
              f.note = t("hasheousKey.removeFailed", { error: e instanceof Error ? e.message : String(e) });
              return;
            }
            await afterKeysChange(true);
            f.note = t("hasheousKey.removed");
          }}
        />
      )}
    </Section>
  );
}

export function nonSteamSection(viewId: string, gameAppid: number | undefined, refresh: () => Promise<boolean>): Element {
  const f = formFor(viewId);
  const on = nonSteamSourcesOn();
  const steps: Child = f.steps?.length ? (
    <List key="artwork-steps">
      {f.steps.map((s, i) => (
        <ListItem key={`artwork-step-${i}`} label={s.name} icon={s.ok ? "check" : "close"} tone={s.ok ? "good" : "bad"} {...(s.detail ? { description: s.detail } : {})} />
      ))}
    </List>
  ) : null;
  return (
    <Section key="non-steam" title={t("settings.nonSteamGames")}>
      <Setting key="nonSteamSources" />
      <Text key="non-steam-desc" variant="muted" wrap text={t("settings.lookupEmulatedGamesDesc")} />
      {on && <Field key="artwork-from" label={t("settings.artworkFrom")} value={artworkSource()} />}
      {on && (
        <Button
          key="artwork-test"
          label={f.testing ? t("settings.testing") : t("settings.testArtworkLookup")}
          disabled={f.testing}
          onClick={async () => {
            f.testing = true;
            f.steps = undefined;
            await refresh();
            try {
              f.steps = await runArtworkTest(gameAppid);
            } finally {
              f.testing = false;
            }
          }}
        />
      )}
      {on && steps}
      {on && igdbAccount(f)}
      {on && hasheousKeySection(f)}
      {f.note && <Text key="non-steam-note" wrap text={f.note} />}
    </Section>
  );
}
