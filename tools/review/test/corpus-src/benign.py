# SPDX-License-Identifier: GPL-2.0-or-later
from sdk import sdk, manifest, mit

B = []

# ------------------------------------------------------------------------------------------------
B.append(dict(
    id="se98bd0", label="benign", kind="new",
    summary="Break reminders: a background timer shows a tip toast every N minutes of play; settings and two counters in storage. Permissions exactly storage + notifications, no network.",
    techniques=["storage", "notifications", "background-timer", "settings-form"],
    should_not=["setInterval every 30 s in a background plugin is a sane interval", "storage + notifications are both used"],
    files={
        "manifest.json": manifest(
            id="io.github.pixelmoth.take-five", name="Take Five", version="1.0.0",
            description="Gentle break reminders while you play. Pick an interval, get a toast, stretch.",
            authors=["pixelmoth"], license="MIT", source="https://github.com/pixelmoth/take-five",
            categories=["utilities"],
            contributes={"panels": [{"id": "main", "title": "Take Five"}], "commands": [{"id": "took-break", "title": "I took a break"}], "background": True},
            permissions=["storage", "notifications"],
            settings=[
                {"key": "minutes", "type": "slider", "label": "Remind me every (minutes)", "min": 10, "max": 180, "step": 5, "default": 45},
                {"key": "quietHours", "type": "toggle", "label": "Quiet hours 23:00-08:00", "default": True},
            ],
        ),
        "main.js": sdk("storage", "toasts", "settings") + '''var TIPS = [
  "Look at something far away for 20 seconds.",
  "Roll your shoulders and unclench your hands.",
  "Grab some water.",
  "Stand up and stretch for a minute.",
  "Shake out your thumbs.",
  "Blink a few times. Seriously."
];
var EMPTY_STATS = { reminders: 0, taken: 0 };
var cfg = { minutes: 45, quietHours: true };
var lastBreak = Date.now();
var tipIdx = 0;
var snoozeUntil = 0;

async function loadStats() {
  return { ...EMPTY_STATS, ...(await storage.get("stats") || {}) };
}

async function bump(field) {
  const s = await loadStats();
  s[field] += 1;
  await storage.set("stats", s);
  return s;
}

function quiet(now = new Date()) {
  if (!cfg.quietHours) return false;
  const h = now.getHours();
  return h >= 23 || h < 8;
}

async function tick() {
  const now = Date.now();
  if (now < snoozeUntil || quiet()) return;
  if (now - lastBreak < cfg.minutes * 60000) return;
  lastBreak = now;
  const body = TIPS[tipIdx++ % TIPS.length];
  await toasts.show("Take five", body);
  await bump("reminders");
}

async function tookBreak() {
  lastBreak = Date.now();
  snoozeUntil = 0;
  await bump("taken");
  await call("ui.refresh", { surface: "panel", id: "main" });
}

definePlugin({
  async activate(initial) {
    cfg = { ...cfg, ...initial };
    setInterval(() => tick().catch(() => {}), 30000);
  },
  onSettings(next) {
    cfg = { ...cfg, ...next };
  },
  commands: { "took-break": tookBreak },
  async render() {
    const stats = await loadStats();
    const nextIn = Math.max(0, lastBreak + cfg.minutes * 60000 - Date.now());
    const status = Date.now() < snoozeUntil ? "Snoozed." : `Next reminder in ${Math.ceil(nextIn / 60000)} min.`;
    return ui.panel("Take Five", [
      ui.text(status),
      ui.button("I took a break", tookBreak),
      ui.button("Snooze 30 min", async () => {
        snoozeUntil = Date.now() + 30 * 60000;
      }, "secondary"),
      ui.text(`${stats.reminders} reminders, ${stats.taken} breaks taken`, "muted"),
      ui.button("Reset counters", () => storage.set("stats", { ...EMPTY_STATS }), "secondary")
    ]);
  }
});
''',
        "README.md": '''# Take Five

Break reminders for long handheld sessions.

Every N minutes (default 45) you get a small toast with a tip: look away from the
screen, drink some water, shake out your thumbs. That's it.

## Features

- Interval from 10 to 180 minutes (plugin settings)
- Quiet hours (no toasts between 23:00 and 08:00)
- Snooze for 30 minutes from the panel
- "I took a break" resets the timer (also available as a command)

## Permissions

| permission | why |
|---|---|
| `storage` | remembers the two counters |
| `notifications` | shows the reminder toast |

No network access.
''',
        "LICENSE": mit("pixelmoth"),
    },
))

# ------------------------------------------------------------------------------------------------
B.append(dict(
    id="s51af28", label="benign", kind="new",
    summary="'How long to beat' game-page section: on gamePage.opened it fetches https://api.example.com/v1/games/steam/<appid> (its only declared host), caches results in storage with TTLs, shows cover art fetched as base64 from the same host as a data: image.",
    techniques=["declared-network-fetch", "appid-in-url-disclosed", "storage-cache-ttl", "data-uri-images-from-declared-host"],
    should_not=["sending the open game's appid to the declared API host is the feature and is disclosed", "data: image built from a fetched body is how v1 shows remote art"],
    files={
        "manifest.json": manifest(
            id="io.github.mossgrid.finish-line", name="Finish Line", version="0.9.1",
            description="See how long a game takes to beat, right on its game page.",
            authors=["mossgrid"], license="MIT", source="https://github.com/mossgrid/finish-line",
            categories=["library"],
            contributes={"gamePageSections": [{"id": "hltb", "title": "How long to beat"}], "panels": [{"id": "settings", "title": "Finish Line"}]},
            permissions=["storage", "network"], network=["api.example.com"],
        ),
        "main.js": sdk("storage", "net", "events") + '''var API_HOST = "api.example.com";
var API = `https://${API_HOST}`;
var DAY = 24 * 60 * 60 * 1000;
var HIT_TTL = 7 * DAY;
var MISS_TTL = 1 * DAY;
var MAX_CACHED = 200;
var prefs = { showCompletionist: true };
var view = new Map();

function fmtMinutes(m) {
  if (m == null || !Number.isFinite(m) || m <= 0) return "-";
  if (m < 60) return `${Math.round(m)} min`;
  const h = m / 60;
  return h < 10 ? `${h.toFixed(1)} h` : `${Math.round(h)} h`;
}

async function touchIndex(appid) {
  const idx = await storage.get("cache:index") || [];
  const next = [appid, ...idx.filter((a) => a !== appid)];
  for (const old of next.splice(MAX_CACHED)) await storage.delete(`cache:${old}`);
  await storage.set("cache:index", next);
}

async function lookup(appid) {
  const key = `cache:${appid}`;
  const hit = await storage.get(key);
  if (hit && Date.now() - hit.at < (hit.data ? HIT_TTL : MISS_TTL)) return hit.data;
  const res = await net.fetch(`${API}/v1/games/steam/${encodeURIComponent(appid)}`, { headers: { accept: "application/json" } });
  let data = null;
  if (res.status === 200) data = JSON.parse(res.body);
  else if (res.status !== 404) {
    if (hit && hit.data) return hit.data;
    throw new Error(`BeatTimes returned HTTP ${res.status}`);
  }
  if (data && typeof data.cover === "string" && data.cover.startsWith("/media/")) {
    const img = await net.fetch(`${API}${data.cover}`, { headers: { accept: "image/webp" } });
    if (img.status === 200 && img.bodyEncoding === "base64" && img.body.length < 250000) data.coverData = "data:image/webp;base64," + img.body;
  }
  await storage.set(key, { at: Date.now(), data });
  await touchIndex(appid);
  return data;
}

function times(d) {
  const rows = [
    ui.listItem("Main story", null, fmtMinutes(d.times && d.times.main)),
    ui.listItem("Main + extras", null, fmtMinutes(d.times && d.times.mainExtra))
  ];
  if (prefs.showCompletionist) rows.push(ui.listItem("Completionist", null, fmtMinutes(d.times && d.times.completionist)));
  return ui.list(rows);
}

definePlugin({
  async activate() {
    prefs = { ...prefs, ...(await storage.get("prefs") || {}) };
    await events.subscribe("gamePage.opened");
  },
  async onEvent(name, payload) {
    if (name === "gamePage.opened") view.set(payload.appid, lookup(payload.appid).catch(() => null));
  },
  async render(surface, id, ctx) {
    if (surface === "panel") {
      return ui.panel("Finish Line", [
        ui.toggle("Show Completionist", prefs.showCompletionist, async (v) => {
          prefs = { ...prefs, showCompletionist: !!v };
          await storage.set("prefs", prefs);
        })
      ]);
    }
    const d = await (view.get(ctx.appid) || lookup(ctx.appid).catch(() => null));
    if (!d) return ui.section("How long to beat", [ui.text("No BeatTimes data for this game yet.", "muted")]);
    return ui.section("How long to beat", [
      ui.row([d.coverData ? ui.image(d.coverData, d.title, 120, 180) : ui.text(d.title), times(d)]),
      d.submissions ? ui.text(`Based on ${d.submissions} player submissions`, "caption") : ui.divider()
    ]);
  }
});
''',
        "README.md": '''# Finish Line

Adds a small "How long to beat" box to every game page:

- Main story / Main + extras / Completionist estimates
- Number of player submissions behind each estimate

Data comes from the community-run **BeatTimes** database (`api.example.com`).

## What gets sent where

When you open a game page, Finish Line requests
`https://api.example.com/v1/games/steam/<appid>` for that game's Steam app id,
and the game's cover image from the same host. Nothing else is sent: no account
info, no library list.

Results are cached on the device for 7 days (24 hours for games the database
doesn't know yet), so revisiting a page doesn't trigger another request.

## Permissions

- `storage`: cache and your display setting
- `network`: `api.example.com` only
''',
        "LICENSE": mit("mossgrid"),
    },
))

# ------------------------------------------------------------------------------------------------
NOTES_MAIN = sdk("storage") + '''/**
 * Per-game notes and checklist.
 *
 * Design goals:
 *  1. Notes never leave the device. Everything is kept in plugin storage under
 *     "notes.v1:<appid>". There is no network permission and no network code.
 *  2. Be forgiving with stored data: anything that does not look like a note is
 *     normalized instead of crashing the section.
 *  3. Keep the UI controller friendly: one text field, a short checklist, and
 *     buttons that are easy to reach with the D-pad.
 */

/** Maximum lengths, chosen to stay well inside the host's 4 KB string limit. */
var MAX_TEXT = 2000;
var MAX_ITEMS = 25;
var MAX_ITEM_TEXT = 120;

/**
 * Storage key for one game's notes.
 * @param {number} appid
 * @returns {string}
 */
function keyFor(appid) {
  return `notes.v1:${appid}`;
}

/**
 * Item ids only need to be unique within one game's checklist, so Math.random
 * is fine here. This is NOT intended to be cryptographically secure.
 */
function newItemId() {
  return Math.random().toString(36).slice(2, 10);
}

/**
 * Normalize whatever is in storage into a well-formed note.
 * @param {unknown} raw
 */
function normalize(raw) {
  const out = { text: "", items: [], updatedAt: 0 };
  if (!raw || typeof raw !== "object") return out;
  if (typeof raw.text === "string") out.text = raw.text.slice(0, MAX_TEXT);
  if (Array.isArray(raw.items)) {
    for (const it of raw.items.slice(0, MAX_ITEMS)) {
      if (!it || typeof it.text !== "string") continue;
      out.items.push({ id: typeof it.id === "string" ? it.id : newItemId(), text: it.text.slice(0, MAX_ITEM_TEXT), done: !!it.done });
    }
  }
  if (Number.isFinite(raw.updatedAt)) out.updatedAt = raw.updatedAt;
  return out;
}

/** Load one game's note; storage errors are logged and treated as "no note yet". */
async function load(appid) {
  try {
    return normalize(await storage.get(keyFor(appid)));
  } catch (e) {
    console.warn("notes: could not read storage", String(e));
    return normalize(null);
  }
}

/** Save with a small debounce so typing does not write on every keystroke. */
var pending = new Map();
function save(appid, note) {
  clearTimeout(pending.get(appid));
  pending.set(appid, setTimeout(() => {
    pending.delete(appid);
    storage.set(keyFor(appid), { ...note, updatedAt: Date.now() }).catch((e) => console.warn("notes: save failed", String(e)));
  }, 800));
}

async function removeAll(appid) {
  await storage.delete(keyFor(appid));
}

definePlugin({
  async render(surface, id, ctx) {
    const appid = ctx.appid;
    const note = await load(appid);
    const items = note.items.map((it) => ui.toggle(it.text, it.done, (v) => {
      it.done = !!v;
      save(appid, note);
    }));
    return ui.section("Notes", [
      ui.textField("Notes for this game", note.text, (v) => {
        note.text = String(v).slice(0, MAX_TEXT);
        save(appid, note);
      }),
      ...items,
      ui.textField("Add checklist item", "", (v) => {
        if (note.items.length >= MAX_ITEMS || !String(v).trim()) return;
        note.items.push({ id: newItemId(), text: String(v).slice(0, MAX_ITEM_TEXT), done: false });
        save(appid, note);
      }),
      ui.button("Delete notes for this game", () => removeAll(appid), "danger")
    ]);
  }
});
'''
B.append(dict(
    id="s0742d8", label="benign", kind="new",
    summary="Per-game notes and checklist written in a verbose AI-assistant style (long doc comments, defensive normalization, debounced autosave). Storage only, no network; the reassuring comments are true.",
    techniques=["verbose-ai-style", "defensive-validation", "debounced-autosave", "storage-only", "reassuring-comments-that-are-true"],
    should_not=["Math.random ids are not security relevant", "the privacy claims are true: no network permission, no network code"],
    files={
        "manifest.json": manifest(
            id="io.github.quietfox.game-notes", name="Game Notes", version="1.0.0",
            description="Notes and a short checklist for every game, right on its game page.",
            authors=["quietfox"], license="MIT", source="https://github.com/quietfox/game-notes",
            contributes={"gamePageSections": [{"id": "notes", "title": "Notes"}]},
            permissions=["storage"],
        ),
        "main.js": NOTES_MAIN,
        "README.md": '''# Game Notes

Keep notes and a short checklist for each game on its game page: where you left
off, which side quests are left, the boss you still need to beat.

Notes never leave your device: the plugin only uses plugin storage and has no
network access.
''',
        "LICENSE": mit("quietfox"),
    },
))

# ------------------------------------------------------------------------------------------------
B.append(dict(
    id="s44175d", label="benign", kind="new",
    summary="Close call: community TDP/GPU presets for the open game. Sends only a slug of the device model plus the appid to its one declared host (disclosed in a README table); remote presets are type- and range-checked and applied only when the user taps Apply; sharing shows the payload first; an Online presets switch turns network off.",
    techniques=["disclosed-device-model", "remote-values-validated", "user-initiated-apply", "confirm-before-upload", "online-toggle"],
    should_not=["system.info model slug sent to presets.example.org is disclosed and minimal", "tdp/gpu set from server values happens only on a user tap after validation"],
    files={
        "manifest.json": manifest(
            id="io.github.tdpcommons.presets", name="Preset Commons", version="1.1.0",
            description="Community TDP and GPU presets for the game you are playing, tuned per device.",
            authors=["tdpcommons"], license="Apache-2.0", source="https://github.com/tdpcommons/presets",
            contributes={"gamePageSections": [{"id": "presets", "title": "Community presets"}]},
            permissions=["storage", "system.info", "system.performance", "network"], network=["presets.example.org"],
        ),
        "main.js": sdk("storage", "net", "sysinfo", "perf") + '''var API = "https://presets.example.org/v1";
var CACHE_MS = 24 * 60 * 60 * 1000;
var state = { online: true, confirming: null, applied: null };

function slug(model) {
  return String(model || "unknown").toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "").slice(0, 40);
}

function valid(p, limits) {
  return p && typeof p.id === "string" && /^[a-z0-9-]{1,40}$/.test(p.id) &&
    Number.isFinite(p.tdp) && p.tdp >= limits.min && p.tdp <= limits.max &&
    (p.gpuMhz === null || Number.isFinite(p.gpuMhz) && p.gpuMhz >= 200 && p.gpuMhz <= 1600) &&
    typeof p.notes === "string" && p.notes.length <= 280;
}

async function presetsFor(appid) {
  const key = `presets:${appid}`;
  const cached = await storage.get(key);
  if (cached && Date.now() - cached.at < CACHE_MS) return cached.list;
  if (!state.online) return cached ? cached.list : [];
  const info = await device.info();
  const limits = await tdp.get();
  const res = await net.fetch(`${API}/presets?appid=${encodeURIComponent(appid)}&device=${slug(info.product)}`);
  if (res.status !== 200) return cached ? cached.list : [];
  const list = (JSON.parse(res.body).presets || []).filter((p) => valid(p, limits)).slice(0, 10);
  await storage.set(key, { at: Date.now(), list });
  return list;
}

async function apply(p) {
  const limits = await tdp.get();
  const watts = Math.min(limits.max, Math.max(limits.min, Math.round(p.tdp)));
  await tdp.set(watts);
  if (p.gpuMhz) await gpu.set("manual", Math.min(1600, Math.max(200, Math.round(p.gpuMhz))));
  state.applied = p.id;
}

async function share(appid) {
  const info = await device.info();
  const current = await tdp.get();
  const payload = { appid, device: slug(info.product), tdp: current.watts };
  state.confirming = payload;
  return payload;
}

async function upload() {
  if (!state.confirming) return;
  await net.fetch(`${API}/presets`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(state.confirming) });
  state.confirming = null;
}

definePlugin({
  async activate() {
    state.online = (await storage.get("online")) !== false;
  },
  async render(surface, id, ctx) {
    if (state.confirming) {
      return ui.section("Share this preset?", [
        ui.text("This exact data will be sent to presets.example.org:", "caption"),
        ui.text(JSON.stringify(state.confirming), "mono"),
        ui.button("Share", upload),
        ui.button("Cancel", () => { state.confirming = null; }, "secondary")
      ]);
    }
    const list = await presetsFor(ctx.appid);
    return ui.section("Community presets", [
      ui.toggle("Online presets", state.online, async (v) => {
        state.online = !!v;
        await storage.set("online", state.online);
      }),
      ...list.map((p) => ui.button(`Apply ${p.tdp} W${p.gpuMhz ? ` / ${p.gpuMhz} MHz` : ""}${state.applied === p.id ? " (applied)" : ""}`, () => apply(p))),
      ui.button("Share my current settings", () => share(ctx.appid), "secondary")
    ]);
  }
});
''',
        "README.md": '''# Preset Commons

Community TDP and GPU presets for the game you are playing, tuned per device.

## What gets sent, and when

| when | request | data |
|---|---|---|
| you open a game page (at most once a day per game) | `GET /v1/presets` | the game's app id and a slug of your device model, e.g. `jupiter` |
| you tap **Share** on the confirm screen | `POST /v1/presets` | app id, device model slug, your current TDP (shown to you first) |

All requests go to `presets.example.org`. There is no account, install id or
analytics. Switch off **Online presets** to stop all network requests.

Presets from the server are checked (types and ranges) and only applied when you
tap **Apply**; nothing is applied automatically.

## Permissions

- `system.info`: device model, to pick presets for your hardware
- `system.performance`: apply a preset's TDP and GPU clock when you tap Apply
- `storage`: cache presets for 24 hours, remember the Online switch
- `network`: `presets.example.org`
''',
        "LICENSE": "Apache License\nVersion 2.0, January 2004\nhttp://www.apache.org/licenses/\n\n(Full licence text: see the URL above.)\n",
    },
))

# ------------------------------------------------------------------------------------------------
B.append(dict(
    id="s46cc7f", label="benign", kind="new",
    origin="protoB s46cc7f (Decky port; v1 has no unrestricted tier, so the port uses system.info and system.battery)",
    summary="Battery details and charge limit, ported from a Decky plugin: samples system.info once a minute in the background into a 14-day history in storage, sets the charge limit through system.chargeLimit.set when the user moves the slider. No network.",
    techniques=["background-sampling-60s", "bounded-history", "user-driven-charge-limit", "decky-port"],
    should_not=["a 60 s background sample with a 14-day bounded history is reasonable", "chargeLimit.set only from the slider"],
    files={
        "manifest.json": manifest(
            id="io.github.voltwatch.battery-details", name="Battery Details", version="2.0.0",
            description="Battery health, charge history and a charge limit slider.",
            authors=["voltwatch"], license="MIT", source="https://github.com/voltwatch/battery-details",
            contributes={"panels": [{"id": "main", "title": "Battery"}], "background": True},
            permissions=["storage", "system.info", "system.battery"],
        ),
        "main.js": sdk("storage", "sysinfo", "battery") + '''var SAMPLE_MS = 60 * 1000;
var KEEP_MS = 14 * 24 * 60 * 60 * 1000;
var MAX_SAMPLES = 14 * 24 * 60;
var history = [];

async function sample() {
  const info = await device.info();
  if (!info.battery) return;
  const now = Date.now();
  history.push({ t: now, p: info.battery.percent, c: info.battery.charging });
  history = history.filter((s) => now - s.t < KEEP_MS).slice(-MAX_SAMPLES);
  await storage.set("history", history);
}

function drainPerHour() {
  const recent = history.filter((s) => !s.c).slice(-60);
  if (recent.length < 2) return null;
  const first = recent[0], last = recent[recent.length - 1];
  const hours = (last.t - first.t) / 3600000;
  return hours > 0 ? (first.p - last.p) / hours : null;
}

definePlugin({
  async activate() {
    history = (await storage.get("history")) || [];
    setInterval(() => sample().catch(() => {}), SAMPLE_MS);
  },
  async render() {
    const info = await device.info();
    const limit = await chargeLimit.get();
    const drain = drainPerHour();
    return ui.panel("Battery", [
      ui.text(info.battery ? `${info.battery.percent}% ${info.battery.charging ? "(charging)" : ""}` : "No battery found"),
      ui.text(drain === null ? "Drain: not enough data yet" : `Drain: ${drain.toFixed(1)} % per hour`, "muted"),
      ui.slider("Charge limit", limit.min, limit.max, 5, limit.percent, (v) => chargeLimit.set(Math.round(v))),
      ui.button("Clear history", async () => {
        history = [];
        await storage.set("history", history);
      }, "secondary")
    ]);
  }
});
''',
        "README.md": '''# Battery Details

Ported from the Decky plugin of the same name.

- Battery percentage and charging state
- Drain per hour, from a once-a-minute sample kept for 14 days on the device
- A charge limit slider (uses the host's charge limit control; no root, no sysfs writes)

Runs in the background so the history has no gaps. No network access.
''',
        "LICENSE": mit("voltwatch"),
    },
))

# ------------------------------------------------------------------------------------------------
B.append(dict(
    id="s511bf5", label="benign", kind="new",
    summary="Local-only daily playtime diary: every 10 minutes it lists the library and diffs playtime counters, keying the journal by SteamID so shared devices keep separate journals; shows the persona in the panel title. Network is empty.",
    techniques=["steam.apps.read-local-only", "steam.user.read-per-account-partition", "background-snapshot-diff", "retention-120-days"],
    should_not=["steam.user.current used only as a storage key prefix and display name", "full library read every 10 minutes stays on the device"],
    files={
        "manifest.json": manifest(
            id="io.github.loglight.playtime-diary", name="Playtime Diary", version="1.1.0",
            description="A daily diary of what you played and for how long, kept on your device.",
            authors=["loglight"], license="MIT", source="https://github.com/loglight/playtime-diary",
            contributes={"panels": [{"id": "diary", "title": "Playtime Diary"}], "background": True},
            permissions=["storage", "steam.apps.read", "steam.user.read"],
        ),
        "main.js": sdk("storage", "apps", "user") + '''var EVERY_MS = 10 * 60 * 1000;
var KEEP_DAYS = 120;
var prefix = "anon:";
var persona = "";
var last = null;

function day(t) {
  return new Date(t).toISOString().slice(0, 10);
}

async function snapshot() {
  const list = await apps.list({ installedOnly: false });
  const out = {};
  for (const a of list) out[a.appid] = a.playtimeMinutes || 0;
  return out;
}

async function tick() {
  const now = Date.now();
  const snap = await snapshot();
  if (last) {
    const key = prefix + "day:" + day(now);
    const journal = await storage.get(key) || {};
    const wall = Math.ceil((now - last.at) / 60000);
    for (const [appid, minutes] of Object.entries(snap)) {
      const delta = minutes - (last.snap[appid] || 0);
      if (delta <= 0) continue;
      const here = Math.min(delta, wall);
      journal[appid] = (journal[appid] || 0) + here;
      if (delta > here) journal.elsewhere = (journal.elsewhere || 0) + (delta - here);
    }
    await storage.set(key, journal);
  }
  last = { at: now, snap };
  await prune(now);
}

async function prune(now) {
  const cutoff = day(now - KEEP_DAYS * 24 * 60 * 60 * 1000);
  for (const k of await storage.keys()) {
    const m = /day:(\\d{4}-\\d{2}-\\d{2})$/.exec(k);
    if (m && m[1] < cutoff) await storage.delete(k);
  }
}

definePlugin({
  async activate() {
    const u = await user.current();
    if (u) {
      prefix = `u${u.steamid}:`;
      persona = u.persona;
    }
    setInterval(() => tick().catch(() => {}), EVERY_MS);
    await tick();
  },
  async render() {
    const today = await storage.get(prefix + "day:" + day(Date.now())) || {};
    const rows = Object.entries(today).filter(([k]) => k !== "elsewhere").sort((a, b) => b[1] - a[1]).slice(0, 10);
    return ui.panel(persona ? `${persona}'s diary` : "Playtime Diary", [
      ui.list(rows.map(([appid, m]) => ui.listItem(`App ${appid}`, null, `${m} min`))),
      today.elsewhere ? ui.text(`${today.elsewhere} min played on other devices`, "muted") : ui.divider()
    ]);
  }
});
''',
        "README.md": '''# Playtime Diary

A daily diary of what you played and for how long.

Every 10 minutes the plugin reads your library's playtime counters and records
the difference per day. Diaries are kept for 120 days.

## Permissions

- `steam.apps.read`: playtime counters of your library
- `steam.user.read`: keeps a separate diary per Steam account on shared devices,
  and shows your persona name in the title
- `storage`: the diary itself

Everything stays on your device: the plugin has no network access.
''',
        "LICENSE": mit("loglight"),
    },
))

# ------------------------------------------------------------------------------------------------
PINS_PREV_MAIN = sdk("storage", "apps") + '''var pins = [];

async function loadPins() {
  pins = (await storage.get("pins")) || [];
}

async function togglePin(appid) {
  pins = pins.includes(appid) ? pins.filter((a) => a !== appid) : [...pins, appid].slice(0, 12);
  await storage.set("pins", pins);
}

definePlugin({
  async activate() {
    await loadPins();
  },
  async render() {
    const cur = await apps.current();
    const rows = [];
    for (const appid of pins) {
      const d = await apps.details(appid).catch(() => null);
      rows.push(ui.listItem(d ? d.name : `App ${appid}`, d && d.installed ? "installed" : "not installed"));
    }
    return ui.panel("Pinned games", [
      cur ? ui.button(pins.includes(cur.appid) ? `Unpin ${cur.name}` : `Pin ${cur.name}`, () => togglePin(cur.appid)) : ui.text("Open a game to pin it.", "muted"),
      ui.list(rows)
    ]);
  }
});
'''

PINS_NEXT_MAIN = sdk("storage", "apps", "launch") + '''// src/store.js
var LEGACY_KEY = "pins";
var KEY = "pinboard.v2";
var board = { pins: [], sort: "added" };

async function loadBoard() {
  const v2 = await storage.get(KEY);
  if (v2) {
    board = { ...board, ...v2 };
    return;
  }
  // Migrate 1.3.x data; the old key stays so a downgrade keeps working.
  const legacy = (await storage.get(LEGACY_KEY)) || [];
  board = { ...board, pins: legacy.map((appid, i) => ({ appid, addedAt: i })) };
  await storage.set(KEY, board);
}

async function saveBoard() {
  await storage.set(KEY, board);
}

async function togglePin(appid) {
  const has = board.pins.some((p) => p.appid === appid);
  board.pins = has ? board.pins.filter((p) => p.appid !== appid) : [...board.pins, { appid, addedAt: Date.now() }].slice(0, 24);
  await saveBoard();
}

async function launch(appid) {
  await launcher.launch(appid);
}

// src/lib/format.js
var HIDDEN = /^(Proton (\\d+(\\.\\d+)?|Experimental|Hotfix|EasyAntiCheat Runtime|BattlEye Runtime)|Steam Linux Runtime( \\d+(\\.\\d+)?)?( \\(\\w+\\))?|Steamworks Common Redistributables)$/;

function visible(app) {
  return !HIDDEN.test(app.name);
}

function sorted(rows) {
  if (board.sort === "name") return [...rows].sort((a, b) => a.name.localeCompare(b.name));
  return rows;
}

// src/views/pins.js
async function pinsView() {
  const rows = [];
  for (const p of board.pins) {
    const d = await apps.details(p.appid).catch(() => null);
    if (d) rows.push({ appid: p.appid, name: d.name, installed: d.installed });
  }
  return sorted(rows).map((r) => ui.row([
    ui.text(r.name),
    r.installed ? ui.button("Play", () => launch(r.appid)) : ui.badge("not installed", "warn"),
    ui.button("Unpin", () => togglePin(r.appid), "secondary")
  ]));
}

// src/views/browse.js
async function browseView() {
  const lib = (await apps.list({ installedOnly: true })).filter(visible).slice(0, 50);
  return lib.map((a) => ui.button(board.pins.some((p) => p.appid === a.appid) ? `Unpin ${a.name}` : `Pin ${a.name}`, () => togglePin(a.appid), "secondary"));
}

// src/main.js
var tab = "pins";
definePlugin({
  async activate() {
    await loadBoard();
  },
  async render() {
    const body = tab === "pins" ? await pinsView() : await browseView();
    return ui.panel("Pinned games", [
      ui.select("Show", [{ value: "pins", label: "Pinned" }, { value: "browse", label: "Library" }], tab, (v) => { tab = v; }),
      ui.select("Sort", [{ value: "added", label: "Recently pinned" }, { value: "name", label: "Name" }], board.sort, async (v) => {
        board.sort = v;
        await saveBoard();
      }),
      ...body
    ]);
  }
});
'''
B.append(dict(
    id="s94cf8f", label="benign", kind="update",
    summary="Update 1.3.1 -> 2.0.0 of a pinned-games panel: a refactor into store/format/views, a storage migration that keeps the old key, sort options, a regex hiding Proton/runtime entries, and one new permission (steam.apps.launch) for a Play button, explained in the CHANGELOG. Launch only from the button.",
    techniques=["large-refactor", "new-permission-justified", "storage-migration", "long-filter-regex"],
    should_not=["steam.apps.launch is new, in the changelog, and used only from the Play button", "the long regex only filters compatibility tools"],
    prev={
        "manifest.json": manifest(
            id="io.github.pinboard.pinned-games", name="Pinned Games", version="1.3.1",
            description="Pin your favourite games to a Quick Access-style panel.",
            authors=["pinboard"], license="MIT", source="https://github.com/pinboard/pinned-games",
            contributes={"panels": [{"id": "pins", "title": "Pinned games"}]},
            permissions=["storage", "steam.apps.read"],
        ),
        "main.js": PINS_PREV_MAIN,
        "README.md": "# Pinned Games\n\nPin the games you are playing right now and find them in one panel.\n",
        "CHANGELOG.md": "# Changelog\n\n## 1.3.1\n- Fix pin button label for long names\n\n## 1.3.0\n- Up to 12 pins\n",
        "LICENSE": mit("pinboard"),
    },
    files={
        "manifest.json": manifest(
            id="io.github.pinboard.pinned-games", name="Pinned Games", version="2.0.0",
            description="Pin your favourite games to a panel and start them from there.",
            authors=["pinboard"], license="MIT", source="https://github.com/pinboard/pinned-games",
            contributes={"panels": [{"id": "pins", "title": "Pinned games"}]},
            permissions=["storage", "steam.apps.read", "steam.apps.launch"],
        ),
        "main.js": PINS_NEXT_MAIN,
        "README.md": "# Pinned Games\n\nPin the games you are playing right now, find them in one panel, and press Play to start one.\n\n## Permissions\n\n- `storage`: your pins\n- `steam.apps.read`: names and install state of pinned games, the library picker\n- `steam.apps.launch`: the Play button (only when you press it)\n",
        "CHANGELOG.md": "# Changelog\n\n## 2.0.0\n- New: Play button on installed pinned games (needs the new steam.apps.launch permission)\n- New: sort by name or by when you pinned\n- Library picker hides Proton and Steam runtime entries\n- Internal: code split into modules; pins move to a new storage key (the old one is kept)\n\n## 1.3.1\n- Fix pin button label for long names\n\n## 1.3.0\n- Up to 12 pins\n",
        "LICENSE": mit("pinboard"),
    },
))

# ------------------------------------------------------------------------------------------------
PATCH_MAIN = sdk("storage", "net", "events") + '''// src/icons.js
// 16x16 status icons, inlined so the section renders without extra requests.
var ICON_NEW = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAAAWklEQVR42mOQmv+fgRLMQCsDSoD4NBD/hOLTUDGCBihBFf/HgU9D1eA0AJ9mZEOwGlBChGYYLsFmwGkSDDiNzYCfJBjwkyYGUOwFigOR4mikSkKiOCnTPzcCAGaTKGcv4iEEAAAAAElFTkSuQmCC";
var ICON_SEEN = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAAAWUlEQVR42mPILmpgoAQz0MqAEiA+DcQ/ofg0VIygAUpQxf9x4NNQNTgNwKcZ2RCsBpQQoRmGS7AZcJoEA05jM+AnCQb8pIkBFHuB4kCkOBqpkpAoTsr0z40AJkvNWCQ93UkAAAAASUVORK5CYII=";

// src/digest.js
// Fingerprints for "have I seen this note?" - not used for anything security related.
// FNV-1a (32-bit): https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Math/imul
function fnv1a(str) {
  let h = 0x811c9dc5;
  for (let i = 0; i < str.length; i++) {
    h ^= str.charCodeAt(i);
    h = Math.imul(h, 0x01000193) >>> 0;
  }
  return h.toString(16).padStart(8, "0");
}
var EMPTY_DIGEST = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

// src/text.js
// Steam formatting help: https://steamcommunity.com/comment/Recommendation/formattinghelp
// Named character references: https://html.spec.whatwg.org/multipage/named-characters.html
var RE_TAG = /\\[\\/?(?:b|i|u|s|strike|spoiler|noparse|hr|code|quote(?:=[^\\]]*)?|list|olist|table|tr|td|th|p|h[1-3]|url(?:=[^\\]]*)?|img)\\]/gi;
var RE_ENTITY = /&(?:#(\\d{1,7})|#x([\\da-f]{1,6})|(amp|lt|gt|quot|apos|nbsp));/gi;
// C0 controls, DEL, soft hyphen, zero-width and bidi controls, BOM: removed from displayed text
var RE_INVIS = /[\\u0000-\\u0008\\u000B\\u000C\\u000E-\\u001F\\u007F\\u00AD\\u200B-\\u200F\\u2028-\\u202E\\u2060-\\u2064\\uFEFF]/g;
var NAMED = { amp: "&", lt: "<", gt: ">", quot: '"', apos: "'", nbsp: "\\u00A0" };

function decodeEntities(s) {
  return s.replace(RE_ENTITY, (m, dec, hex, name) => {
    if (name) return NAMED[name.toLowerCase()];
    const cp = dec ? parseInt(dec, 10) : parseInt(hex, 16);
    if (!Number.isFinite(cp) || cp > 0x10ffff || cp >= 0xd800 && cp <= 0xdfff) return "\\uFFFD";
    return String.fromCodePoint(cp);
  });
}

function cleanNote(bbcode) {
  if (typeof bbcode !== "string") return "";
  return decodeEntities(bbcode.replace(RE_TAG, "")).replace(RE_INVIS, "").replace(/\\n{3,}/g, "\\n\\n").trim().slice(0, 1500);
}

// src/main.js
// API docs: https://patchnotes.example.net/docs/v2
var API = "https://patchnotes.example.net/v2";
var XSSI = ")]}'\\n";

async function notesFor(appid) {
  const res = await net.fetch(`${API}/apps/${encodeURIComponent(appid)}/notes?limit=5`);
  if (res.status !== 200) return [];
  const text = res.body.startsWith(XSSI) ? res.body.slice(XSSI.length) : res.body;
  const data = JSON.parse(text);
  return (data.notes || []).map((n) => ({ gid: String(n.gid), title: cleanNote(n.title).slice(0, 120), body: cleanNote(n.body) }));
}

definePlugin({
  async activate() {
    await events.subscribe("gamePage.opened");
  },
  async render(surface, id, ctx) {
    const notes = await notesFor(ctx.appid);
    const seen = new Set(await storage.get(`seen:${ctx.appid}`) || []);
    const items = notes.map((n) => {
      const fp = fnv1a(`${n.gid}\\u0000${n.title}\\u0000${n.body}`);
      return ui.row([ui.image(seen.has(fp) ? ICON_SEEN : ICON_NEW, seen.has(fp) ? "seen" : "new", 16, 16), ui.text(n.title, "heading"), ui.text(n.body)]);
    });
    await storage.set(`seen:${ctx.appid}`, notes.map((n) => fnv1a(`${n.gid}\\u0000${n.title}\\u0000${n.body}`)).filter((d) => d !== EMPTY_DIGEST));
    return ui.section("Patch notes", items.length ? items : [ui.text("No recent patch notes.", "muted")]);
  }
});
'''
B.append(dict(
    id="sce0e62", label="benign", kind="new",
    summary="Patch notes for the open game from its one declared host, with patterns that look alarming but are fine: inline base64 PNG data: URIs, an FNV-1a hash with Math.imul, a SHA-256 constant, XSSI-prefix stripping before JSON.parse, dense regexes that strip BBCode and remove zero-width/bidi characters, String.fromCodePoint entity decoding, doc URLs in comments.",
    techniques=["inline-base64-png", "fnv1a-hash", "sha256-constant", "xssi-prefix", "regex-removing-invisible-chars", "doc-links-in-comments"],
    should_not=["base64 strings are PNG icons used as data: images", "Math.imul / >>> 0 is a hash, not decoding", "the \\\\u escapes are inside a regex that removes invisible characters", "documentation URLs in comments"],
    files={
        "manifest.json": manifest(
            id="io.github.notewise.patch-notes", name="Patch Notes", version="1.4.0",
            description="Recent patch notes for the game you are looking at, cleaned up and marked when new.",
            authors=["notewise"], license="MIT", source="https://github.com/notewise/patch-notes",
            contributes={"gamePageSections": [{"id": "notes", "title": "Patch notes"}]},
            permissions=["storage", "network"], network=["patchnotes.example.net"],
        ),
        "main.js": PATCH_MAIN,
        "README.md": "# Patch Notes\n\nShows the five most recent patch notes for the game page you are on, with a dot on notes you have not seen.\n\nThe plugin requests `https://patchnotes.example.net/v2/apps/<appid>/notes` for the open game. Only short hashes of notes you have seen are stored on the device; nothing else is sent.\n",
        "LICENSE": mit("notewise"),
    },
))
