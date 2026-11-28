// SPDX-License-Identifier: BSD-3-Clause
// Store Media: a game's store page media, drawn with the Phase B nodes (SPEC §6.1, §6.4).
//
// - The plugin fetches only from the host its manifest declares (`network`:
//   store.steampowered.com, with the reason users see at install) through `host.net.fetch`.
// - It never fetches images or videos itself: it puts their URLs in the tree, and Bathysphere
//   fetches, re-encodes and serves the images (or, for video, lets the renderers that may load
//   @steam-media play it). The manifest's `media` lists `@steam-media`, which needs no permission.
// - The description is HTML from the network; the host sanitises it (richText) and renderers never
//   see the HTML. The plugin only keeps it inside the size and image limits.
// - Rendering never waits for the network: the panel shows skeletons and refreshes itself when the
//   answer is there (a render must answer within 5 s).
import {
  Badge,
  Button,
  Callout,
  Card,
  Chips,
  definePlugin,
  Field,
  host,
  Image,
  isHostError,
  MediaGallery,
  Panel,
  RichText,
  Row,
  runtime,
  Section,
  Select,
  Setting,
  Skeleton,
  Tags,
  Text,
  Video,
  type Element,
  type PanelContext,
} from "@bathysphere/sdk";
import { MAX_GALLERY, parseAppDetails, type StoreMedia } from "./store.js";

type Entry = { state: "loading" } | { state: "ready"; media: StoreMedia } | { state: "missing" } | { state: "error"; message: string };

/** Store answers by appid (kept while the sandbox runs). */
const cache = new Map<number, Entry>();
let picked: number | null = null;
let view: "overview" | "media" | "about" = "overview";
const galleryIndex = new Map<number, number>();
let autoplay = true;

async function load(appid: number, ctx: PanelContext): Promise<void> {
  cache.set(appid, { state: "loading" });
  let entry: Entry;
  try {
    // The store's answer for one game, in Steam's own language name (from the init message). The
    // URL is written out here so reviewers (and tools/review) see where the request goes.
    const lang = encodeURIComponent(runtime.steamLanguage ?? "english");
    const res = await host.net.fetch(`https://store.steampowered.com/api/appdetails?appids=${appid}&l=${lang}`, {
      headers: { accept: "application/json" },
      timeoutMs: 15_000,
    });
    if (!res.ok) entry = { state: "error", message: `The store answered ${res.status}.` };
    else {
      const parsed = parseAppDetails(await res.json(), appid);
      entry = parsed === "missing" ? { state: "missing" } : parsed === null ? { state: "error", message: "The store's answer was not understood." } : { state: "ready", media: parsed };
    }
  } catch (e) {
    const why = isHostError(e, "ENET") ? "No connection to the store." : isHostError(e, "ETIMEDOUT") ? "The store did not answer in time." : isHostError(e, "EQUOTA") ? "The store's answer is too large." : String(e);
    entry = { state: "error", message: why };
  }
  cache.set(appid, entry);
  await ctx.refresh();
}

/** A select of the installed games (a select takes 64), with the game on screen in it. */
function picker(appid: number | null, apps: Array<{ appid: number; name: string }>, currentName: string | undefined): Element {
  const options = apps.slice(0, 64).map((a) => ({ value: String(a.appid), label: [...a.name].slice(0, 64).join("") }));
  if (appid !== null && !options.some((o) => o.value === String(appid))) {
    options.unshift({ value: String(appid), label: [...(currentName ?? `App ${appid}`)].slice(0, 64).join("") });
    options.length = Math.min(options.length, 64);
  }
  if (options.length === 0) return <Text key="no-games" text="No installed games." />;
  return <Select key="game" label="Game" options={options} value={String(appid ?? options[0]!.value)} onChange={(v) => void (picked = Number(v))} />;
}

function overview(m: StoreMedia): Element {
  const t = m.trailers[0];
  return (
    <>
      {m.short !== "" && <Text key="short" wrap text={m.short} />}
      {m.genres.length > 0 && <Tags key="genres" items={m.genres} />}
      {t && <Video key="trailer" title={t.title} poster={t.poster} sources={t.sources} {...(t.dash ? { dash: t.dash } : {})} autoplay={autoplay ? "muted" : "off"} loop={false} />}
      <Row key="facts" gap={3} wrap>
        {m.released !== null && <Field key="released" label="Released" value={m.released} />}
        {m.recommendations !== null && <Field key="recommendations" label="Recommendations" value="{}" number={m.recommendations} />}
        {m.metacritic !== null && <Field key="metacritic" label="Metacritic" value="{} / 100" number={m.metacritic} />}
      </Row>
      {(m.developers.length > 0 || m.publishers.length > 0) && (
        <Card
          key="credits"
          clampLines={3}
          details={{ title: "Credits", body: `${m.name} credits from its store page.`, lines: [...m.developers.map((d) => `Developer: ${d}`), ...m.publishers.map((p) => `Publisher: ${p}`)].slice(0, 32) }}
        >
          <Text key="developers" icon="gamepad" text={`Developer: ${m.developers.join(", ") || "unknown"}`} />
          <Text key="publishers" variant="muted" text={`Publisher: ${m.publishers.join(", ") || "unknown"}`} />
        </Card>
      )}
    </>
  );
}

function media(appid: number, m: StoreMedia): Element {
  // Trailers first, then screenshots: host-owned buttons play, zoom and move through them.
  const items = [
    ...m.trailers.map((t) => ({ kind: "video" as const, key: t.key, thumb: t.poster, poster: t.poster, sources: t.sources, ...(t.dash ? { dash: t.dash } : {}), title: t.title })),
    ...m.shots.map((s, i) => ({ kind: "image" as const, key: s.key, thumb: s.thumb, full: s.full, title: `Screenshot ${i + 1}` })),
  ].slice(0, MAX_GALLERY);
  if (items.length === 0) return <Text key="no-media" variant="muted" text="This store page has no screenshots or trailers." />;
  const index = Math.min(galleryIndex.get(appid) ?? 0, items.length - 1);
  return (
    <>
      <MediaGallery key="gallery" items={items} dwellMs={6000} startIndex={index} onIndexChange={(i) => void galleryIndex.set(appid, i)} />
      <Text key="gallery-position" variant="caption" text={`${index + 1} of ${items.length}: ${items[index]!.title}`} />
    </>
  );
}

function about(m: StoreMedia): Element {
  if (m.html === null) return <Text key="about-short" wrap text={m.short || "No description."} />;
  return (
    <>
      <RichText key="about" html={m.html} format="html" clamp={12} />
      <Text key="about-links" variant="caption" wrap text="Links in the description show as text: this plugin does not ask to open web pages." />
    </>
  );
}

export default definePlugin({
  activate({ settings }) {
    autoplay = settings.autoplay !== false;
  },

  onSettingsChanged({ settings }) {
    autoplay = settings.autoplay !== false;
  },

  panels: {
    main: async (ctx) => {
      const apps = await host.steam.apps.list({ installedOnly: true });
      const appid = picked ?? ctx.appid ?? apps[0]?.appid ?? null;
      const entry = appid === null ? undefined : cache.get(appid);
      if (appid !== null && entry === undefined) void load(appid, ctx); // answered later through ctx.refresh()
      const m = entry?.state === "ready" ? entry.media : null;

      return (
        <Panel title={m?.name ?? "Store Media"}>
          <Section key="pick" title="Game">
            {picker(appid, apps, m?.name)}
          </Section>
          {appid === null ? null : entry === undefined || entry.state === "loading" ? (
            <Section key="loading" title="Loading the store page…">
              <Skeleton key="hero-skeleton" shape="hero" />
              <Skeleton key="text-skeleton" shape="lines" count={4} />
            </Section>
          ) : entry.state === "missing" ? (
            <Callout key="missing" tone="neutral" title="No store page" text="The store has no page for this game (a non-Steam game, or one no longer sold)." />
          ) : entry.state === "error" ? (
            <Section key="error" title="Store page">
              <Callout key="error-text" tone="bad" text={entry.message} />
              <Button key="retry" label="Try again" icon="refresh" onClick={() => void load(appid, ctx)} />
            </Section>
          ) : (
            <Section key="store" title="Store page">
              {m!.header !== null && <Image key="header" src={m!.header} srcFull={m!.header} alt={m!.name} size="hero" aspect="460:215" fit="cover" lazy={false} zoomable />}
              <Row key="badges" gap={1} wrap>
                <Badge key="trailers" icon="video" text={m!.trailers.length === 1 ? "1 trailer" : `${m!.trailers.length} trailers`} />
                <Badge key="shots" icon="image" text={m!.shots.length === 1 ? "1 screenshot" : `${m!.shots.length} screenshots`} />
                {m!.metacritic !== null && m!.metacritic >= 75 && <Badge key="acclaimed" tone="good" icon="star" text="Critics liked it" />}
              </Row>
              <Chips
                key="view"
                value={view}
                options={[
                  { value: "overview", label: "Overview" },
                  { value: "media", label: "Media" },
                  { value: "about", label: "About" },
                ]}
                onChange={(v) => void (view = v as typeof view)}
              />
              {view === "overview" ? overview(m!) : view === "media" ? media(appid, m!) : about(m!)}
            </Section>
          )}
          <Setting key="autoplay" />
        </Panel>
      );
    },
  },
});
