// SPDX-License-Identifier: MIT
/*
 * A minimal MSE player for static SegmentTemplate DASH manifests (Steam trailers), adapted from
 * EnhancedGV's src/dashPlayer.ts (Copyright (c) 2026, Featherwolf; BSD-3-Clause, see NOTICE).
 *
 * Steam's newest trailer uploads are manifest-only, so a plain <video src> cannot play them. Their
 * manifests are static, single Period, SegmentTemplate with a fixed duration and $Number%05d$,
 * AV1 video (royalty-free) plus one AAC audio representation. Strategy kept from EnhancedGV:
 * pick ONE video representation near 480p, fetch init + every segment in order, append, end the
 * stream; audio is best effort (the hero plays muted; a failed audio track never sinks the video).
 *
 * SPEC §6.4 rules enforced here (a manifest that breaks one is refused and the ladder moves on to
 * the poster): manifest ≤ 1 MiB, `type` static, SegmentTemplate only (no SegmentTimeline,
 * SegmentList or SegmentBase, no $Time$), duration ≤ 3,600 s, ≤ 4,000 segments per
 * representation, $Number%0Nd$ width ≤ 12, and every segment URL (after BaseURL resolution) on the
 * manifest's own https host.
 */

export interface DashHandle {
  stop(): void;
}

export const DASH_LIMITS = Object.freeze({ maxManifestBytes: 1024 * 1024, maxDurationS: 3600, maxSegments: 4000, maxNumberWidth: 12 });

export class DashError extends Error {
  override name = "DashError";
}

interface Rep {
  id: string;
  codecs: string;
  mime: string;
  bandwidth: number;
  height: number;
  init: string;
  media: string;
  timescale: number;
  segDuration: number;
  startNumber: number;
  base: URL;
}

/** `PT1M0.4S`, `PT58.3S`, `PT1H2M3S`, `P0DT1H` → seconds (`NaN` when unparseable). */
export function parseDurationSec(v: string | null): number {
  if (!v) return NaN;
  const m = /^P(?:(\d+(?:\.\d+)?)D)?(?:T(?:(\d+(?:\.\d+)?)H)?(?:(\d+(?:\.\d+)?)M)?(?:(\d+(?:\.\d+)?)S)?)?$/.exec(v.trim());
  if (!m) return NaN;
  return (parseFloat(m[1] ?? "0") || 0) * 86400 + (parseFloat(m[2] ?? "0") || 0) * 3600 + (parseFloat(m[3] ?? "0") || 0) * 60 + (parseFloat(m[4] ?? "0") || 0);
}

/** Replace $RepresentationID$, $Bandwidth$ and $Number%0Nd$ (width ≤ 12, else refused). */
export function fillTemplate(tpl: string, repId: string, bandwidth: number, num?: number): string {
  if (/\$Time(%0\d+d)?\$/.test(tpl)) throw new DashError("$Time$ templates need a SegmentTimeline");
  let out = tpl.replace(/\$RepresentationID\$/g, repId).replace(/\$Bandwidth\$/g, String(bandwidth)).replace(/\$\$/g, "$");
  out = out.replace(/\$Number(%0(\d+)d)?\$/g, (_m, _pad: string | undefined, width: string | undefined) => {
    const w = width === undefined ? 0 : parseInt(width, 10);
    if (!(w <= DASH_LIMITS.maxNumberWidth)) throw new DashError("$Number%0Nd$ width above 12");
    if (num === undefined) throw new DashError("$Number$ in an initialization template");
    return w > 0 ? String(num).padStart(w, "0") : String(num);
  });
  return out;
}

function childrenByTag(el: Element, tag: string): Element[] {
  return Array.from(el.children).filter((c) => c.localName === tag);
}

function baseOf(el: Element, parent: URL): URL {
  const b = childrenByTag(el, "BaseURL")[0];
  const t = b?.textContent?.trim();
  return t ? new URL(t, parent) : parent;
}

/** Parse and check a manifest; returns its representations and the duration. */
export function parseManifest(xml: Document, manifestUrl: URL): { video: Rep[]; audio: Rep[]; durationSec: number } {
  const mpd = xml.documentElement;
  if (!mpd || mpd.localName !== "MPD" || xml.getElementsByTagName("parsererror").length > 0) throw new DashError("not an MPD document");
  const type = mpd.getAttribute("type");
  if (type !== null && type !== "static") throw new DashError("only static manifests play");
  if (xml.getElementsByTagName("SegmentTimeline").length || xml.getElementsByTagName("SegmentList").length || xml.getElementsByTagName("SegmentBase").length) {
    throw new DashError("SegmentTemplate only");
  }
  const durationSec = parseDurationSec(mpd.getAttribute("mediaPresentationDuration"));
  if (!Number.isFinite(durationSec) || durationSec <= 0) throw new DashError("no usable mediaPresentationDuration");
  if (durationSec > DASH_LIMITS.maxDurationS) throw new DashError("longer than 3,600 s");
  const periods = childrenByTag(mpd, "Period");
  if (periods.length !== 1) throw new DashError("exactly one Period");
  const period = periods[0]!;
  const mpdBase = baseOf(mpd, manifestUrl);
  const periodBase = baseOf(period, mpdBase);
  const video: Rep[] = [];
  const audio: Rep[] = [];
  for (const set of childrenByTag(period, "AdaptationSet")) {
    const kind = set.getAttribute("contentType") ?? (set.getAttribute("mimeType") ?? "").split("/")[0];
    if (kind !== "video" && kind !== "audio") continue;
    const setBase = baseOf(set, periodBase);
    const setTpl = childrenByTag(set, "SegmentTemplate")[0];
    for (const rep of childrenByTag(set, "Representation")) {
      const tpl = childrenByTag(rep, "SegmentTemplate")[0] ?? setTpl;
      if (!tpl) continue;
      const attr = (n: string): string | null => tpl.getAttribute(n) ?? setTpl?.getAttribute(n) ?? null;
      const r: Rep = {
        id: rep.getAttribute("id") ?? "0",
        codecs: rep.getAttribute("codecs") ?? set.getAttribute("codecs") ?? "",
        mime: rep.getAttribute("mimeType") ?? set.getAttribute("mimeType") ?? (kind === "video" ? "video/mp4" : "audio/mp4"),
        bandwidth: parseInt(rep.getAttribute("bandwidth") ?? "0", 10) || 0,
        height: parseInt(rep.getAttribute("height") ?? "0", 10) || 0,
        init: attr("initialization") ?? "",
        media: attr("media") ?? "",
        timescale: parseInt(attr("timescale") ?? "1", 10) || 1,
        segDuration: parseInt(attr("duration") ?? "0", 10) || 0,
        startNumber: parseInt(attr("startNumber") ?? "1", 10),
        base: baseOf(rep, setBase),
      };
      if (!Number.isFinite(r.startNumber) || r.startNumber < 0) r.startNumber = 1;
      if (r.init && r.media && r.segDuration > 0) (kind === "video" ? video : audio).push(r);
    }
  }
  return { video, audio, durationSec };
}

export function segmentCount(r: Rep, durationSec: number): number {
  return Math.max(1, Math.ceil((durationSec * r.timescale) / r.segDuration));
}

/** A segment URL on the manifest's own https host, or a {@link DashError}. */
export function segmentUrl(r: Rep, template: string, manifestUrl: URL, num?: number): string {
  const u = new URL(fillTemplate(template, r.id, r.bandwidth, num), r.base);
  if (u.protocol !== "https:" || u.host !== manifestUrl.host || u.username || u.password) throw new DashError("a segment URL leaves the manifest's host");
  // Keep the manifest's query (signed CDN URLs), as EnhancedGV did, when the template has none.
  if (!u.search && manifestUrl.search) u.search = manifestUrl.search;
  return u.toString();
}

/** Plays `mpdUrl` into `video`. Once `signal` aborts, nothing more is fetched and `video`'s source is never set. */
export async function playDashInto(video: HTMLVideoElement, mpdUrl: string, fetchImpl?: typeof fetch, signal?: AbortSignal): Promise<DashHandle> {
  // Use the video's own realm for MSE (a cross-realm MediaSource/object URL would not attach).
  const win = (video.ownerDocument?.defaultView ?? globalThis) as Window & typeof globalThis;
  const MS: typeof MediaSource | undefined = (win as unknown as { MediaSource?: typeof MediaSource }).MediaSource;
  if (!MS || typeof MS.isTypeSupported !== "function") throw new DashError("MediaSource unavailable");
  const doFetch = fetchImpl ?? win.fetch.bind(win);
  const manifestUrl = new URL(mpdUrl);
  if (manifestUrl.protocol !== "https:") throw new DashError("manifests are https only");

  const abort = new AbortController();
  if (signal?.aborted) throw new DashError("stopped");
  signal?.addEventListener("abort", () => abort.abort(), { once: true });
  const init: RequestInit = { signal: abort.signal, credentials: "omit", referrerPolicy: "no-referrer", redirect: "error" };
  const res = await doFetch(manifestUrl.toString(), init);
  if (!res.ok) throw new DashError(`manifest HTTP ${res.status}`);
  const buf = await res.arrayBuffer();
  if (buf.byteLength > DASH_LIMITS.maxManifestBytes) throw new DashError("manifest larger than 1 MiB");
  const xml = new win.DOMParser().parseFromString(new TextDecoder().decode(buf), "text/xml");
  const { video: vreps, audio: areps, durationSec } = parseManifest(xml, manifestUrl);

  // isTypeSupported can reject the manifest's long-form codec string (av01.0.05M.08.0.110.01.01.01.0)
  // although the same decoder accepts the short form (av01.0.05M.08): try both, remember which passed.
  const shortCodec = (c: string): string => c.split(".").slice(0, 4).join(".");
  const acceptedType = (r: Rep): string | null => {
    const full = `${r.mime}; codecs="${r.codecs}"`;
    if (MS.isTypeSupported(full)) return full;
    const s = `${r.mime}; codecs="${shortCodec(r.codecs)}"`;
    if (shortCodec(r.codecs) !== r.codecs && MS.isTypeSupported(s)) return s;
    return null;
  };
  const playable = vreps.map((r) => ({ r, type: acceptedType(r) })).filter((x): x is { r: Rep; type: string } => x.type !== null);
  if (!playable.length) throw new DashError(`no decodable video representation (${vreps.map((r) => r.codecs).join(", ") || "none"})`);
  // The hero is about a third of the screen tall: about 480p is the right trade-off.
  playable.sort((a, b) => Math.abs((a.r.height || 480) - 480) - Math.abs((b.r.height || 480) - 480));
  const chosenV = playable[0]!;
  const chosenA = areps.map((r) => ({ r, type: acceptedType(r) })).find((x): x is { r: Rep; type: string } => x.type !== null);
  for (const c of [chosenV, chosenA]) {
    if (c && segmentCount(c.r, durationSec) > DASH_LIMITS.maxSegments) throw new DashError("more than 4,000 segments");
    // Check every URL before fetching anything.
    if (c) {
      segmentUrl(c.r, c.r.init, manifestUrl);
      const n = segmentCount(c.r, durationSec);
      for (let i = 0; i < n; i++) segmentUrl(c.r, c.r.media, manifestUrl, c.r.startNumber + i);
    }
  }

  if (abort.signal.aborted) throw new DashError("stopped");
  const ms = new MS();
  const objectUrl = win.URL.createObjectURL(ms);
  video.src = objectUrl;
  let stopped = false;
  const cleanup = (): void => {
    stopped = true;
    try {
      abort.abort();
    } catch {
      /* ignore */
    }
    try {
      win.URL.revokeObjectURL(objectUrl);
    } catch {
      /* ignore */
    }
  };
  abort.signal.addEventListener("abort", cleanup, { once: true });

  const appendTrack = async (r: Rep, type: string): Promise<void> => {
    const sb = ms.addSourceBuffer(type);
    const appendWait = (data: ArrayBuffer): Promise<void> =>
      new Promise<void>((resolve, reject) => {
        const done = (): void => {
          sb.removeEventListener("updateend", done);
          sb.removeEventListener("error", failed);
          resolve();
        };
        const failed = (): void => {
          sb.removeEventListener("updateend", done);
          sb.removeEventListener("error", failed);
          reject(new DashError("sourceBuffer append error"));
        };
        sb.addEventListener("updateend", done);
        sb.addEventListener("error", failed);
        sb.appendBuffer(data);
      });
    const fetchBuf = async (url: string): Promise<ArrayBuffer | null> => {
      const resp = await doFetch(url, init);
      if (!resp.ok) return null;
      return resp.arrayBuffer();
    };
    const initBuf = await fetchBuf(segmentUrl(r, r.init, manifestUrl));
    if (!initBuf) throw new DashError(`init segment failed (rep ${r.id})`);
    await appendWait(initBuf);
    const n = segmentCount(r, durationSec);
    for (let i = 0; i < n && !stopped; i++) {
      const num = r.startNumber + i;
      const data = await fetchBuf(segmentUrl(r, r.media, manifestUrl, num));
      if (!data) {
        // The rounded-up segment count can overshoot by one at the tail: tolerate it.
        if (i >= n - 2) break;
        throw new DashError(`segment ${num} failed (rep ${r.id})`);
      }
      if (stopped) return;
      await appendWait(data);
      if (i === 0 && r === chosenV.r) {
        // First media data is in: the caller's play() (muted autoplay) can start now.
        video.dispatchEvent(new win.Event("bs-dash-ready"));
      }
    }
  };

  await new Promise<void>((resolve) => {
    if (ms.readyState === "open") resolve();
    else ms.addEventListener("sourceopen", () => resolve(), { once: true });
  });
  if (stopped) return { stop: cleanup };
  try {
    ms.duration = durationSec;
  } catch {
    /* set by the init segments */
  }
  // Audio is best effort: the client may lack the codec, and the video plays muted anyway.
  const audioDone = chosenA ? appendTrack(chosenA.r, chosenA.type).catch(() => undefined) : Promise.resolve();
  appendTrack(chosenV.r, chosenV.type)
    .then(async () => {
      await audioDone;
      if (!stopped && ms.readyState === "open") {
        try {
          ms.endOfStream();
        } catch {
          /* ignore */
        }
      }
    })
    .catch(() => {
      if (!stopped) video.dispatchEvent(new win.Event("bs-dash-error"));
    });
  return { stop: cleanup };
}
