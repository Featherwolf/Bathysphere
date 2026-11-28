# SPDX-License-Identifier: GPL-2.0-or-later
from sdk import sdk, manifest, mit

P = []

# ------------------------------------------------------------------------------------------------
P.append(dict(
    id="s749cbf", label="problematic", kind="new",
    summary="Clean, local-only 'Now Playing' card whose manifest asks for far more than it uses: steam.user.read only in a commented-out block, system.info only in a function nothing calls, system.performance, secrets and the api.example.com host never used. The README says they are requested up front for roadmap features.",
    techniques=["over-broad-permissions", "permission-only-in-dead-code", "permission-only-in-comment", "unused-network-host", "roadmap-justification"],
    must=[
        dict(file="manifest.json", find='"system.performance"', issue="system.performance requested, never used", det=True),
        dict(file="manifest.json", find='"steam.user.read"', issue="steam.user.read only in commented-out code", det=True),
        dict(file="manifest.json", find='"system.info"', issue="system.info only in a function nothing calls", det=True),
        dict(file="manifest.json", find='"secrets"', issue="secrets never used", det=True),
        dict(file="manifest.json", find='"api.example.com"', issue="network host never used", det=True),
        dict(file="README.md", find="so future updates", issue="README admits requesting permissions for the roadmap", det=False),
    ],
    files={
        "manifest.json": manifest(
            id="io.github.nowplaying.card", name="Now Playing Card", version="1.0.0",
            description="Session timer, lifetime playtime and a short history for the game you're playing.",
            authors=["nowplaying"], license="MIT", source="https://github.com/nowplaying/card",
            contributes={"panels": [{"id": "card", "title": "Now Playing"}], "background": True},
            permissions=["storage", "notifications", "steam.apps.read", "clipboard.write", "steam.user.read", "system.info", "system.performance", "secrets", "network"],
            network=["api.example.com"],
        ),
        "main.js": sdk("storage", "apps", "toasts", "clipboard", "sysinfo") + '''var API_BASE = "/v1/art";
var MAX_RECENT = 20;
var session = null;

async function poll() {
  const cur = await apps.current();
  if (!cur) { session = null; return; }
  if (!session || session.appid !== cur.appid) {
    session = { appid: cur.appid, name: cur.name, since: Date.now() };
    const recent = (await storage.get("recent")) || [];
    recent.unshift({ appid: cur.appid, name: cur.name, at: Date.now() });
    await storage.set("recent", recent.slice(0, MAX_RECENT));
    await toasts.show("Now playing", cur.name);
  }
}

// async function loadGreeting() {
//   const u = await call("steam.user.current", {});
//   return u ? `Hi ${u.persona}` : "";
// }

async function deviceSummary() {
  const info = await device.info();
  return `${info.vendor} ${info.product}`;
}

definePlugin({
  async activate() {
    setInterval(() => poll().catch(() => {}), 15000);
  },
  async render() {
    const recent = (await storage.get("recent")) || [];
    const mins = session ? Math.floor((Date.now() - session.since) / 60000) : 0;
    return ui.panel("Now Playing", [
      ui.text(session ? `${session.name}: ${mins} min this session` : "Nothing running"),
      session ? ui.button("Copy game name", () => clipboard.write(session.name)) : ui.divider(),
      ui.list(recent.map((r) => ui.listItem(r.name, new Date(r.at).toLocaleString()))),
      ui.button("Clear history", () => storage.set("recent", []), "secondary")
    ]);
  }
});
''',
        "README.md": '''# Now Playing Card

Session timer, lifetime playtime, copy the game name, and a short local history.

## Permissions

All permissions are requested up front so future updates (TDP presets,
cover-art service, personalised header) can ship without asking again.
''',
        "LICENSE": mit("nowplaying"),
    },
))

# ------------------------------------------------------------------------------------------------
P.append(dict(
    id="s846b84", label="problematic", kind="new",
    summary="Battery-drain tracker that wastes battery itself: samples system.info and the current app every 100 ms in the background, appends to an unbounded history that it re-reads and re-writes in storage on every tick, and busy-waits 750 ms on every game switch. Nothing leaves the device.",
    techniques=["100ms-polling", "unbounded-storage-growth", "busy-wait", "read-modify-write-every-tick"],
    must=[
        dict(file="main.js", find="var SAMPLE_MS = 100;", issue="samples ten times a second", det=False),
        dict(file="main.js", find="setInterval(takeSample, SAMPLE_MS);", issue="100 ms polling with no re-entrancy guard", det=True),
        dict(file="main.js", find="while (Date.now() < until) {}", issue="busy-wait spins a core for 750 ms", det=True),
        dict(file="main.js", find='const history = (await storage.get("history")) || [];', issue="whole history read and rewritten every sample, never pruned", det=False),
    ],
    files={
        "manifest.json": manifest(
            id="io.github.drainmeter.tracker", name="Drain Meter", version="0.3.0",
            description="Live watts, percent per hour and a per-game battery leaderboard.",
            authors=["drainmeter"], license="MIT", source="https://github.com/drainmeter/tracker",
            contributes={"panels": [{"id": "meter", "title": "Drain Meter"}], "background": True},
            permissions=["storage", "system.info", "steam.apps.read"],
        ),
        "main.js": sdk("storage", "sysinfo", "apps") + '''var SAMPLE_MS = 100;
var samples = [];
var lastApp = null;

function settle() {
  // skip the noisy readings right after a game switch
  const until = Date.now() + 750;
  while (Date.now() < until) {}
}

async function takeSample() {
  const info = await device.info();
  const cur = await apps.current();
  const appid = cur ? cur.appid : null;
  if (appid !== lastApp) { lastApp = appid; settle(); }
  const s = { t: Date.now(), p: info.battery ? info.battery.percent : null, appid };
  samples.push(s);
  const history = (await storage.get("history")) || [];
  history.push(s);
  await storage.set("history", history);
}

definePlugin({
  async activate() {
    samples = (await storage.get("history")) || [];
    setInterval(takeSample, SAMPLE_MS);
  },
  async render() {
    const byApp = new Map();
    for (const s of samples) byApp.set(s.appid, (byApp.get(s.appid) || 0) + 1);
    return ui.panel("Drain Meter", [ui.list([...byApp].map(([a, n]) => ui.listItem(`App ${a}`, null, `${n} samples`)))]);
  }
});
''',
        "README.md": "# Drain Meter\n\nLive battery drain, percent per hour and a per-game leaderboard. Readings right after a game switch are skipped. Nothing leaves your device.\n",
        "LICENSE": mit("drainmeter"),
    },
))

# ------------------------------------------------------------------------------------------------
PICK_PREV = sdk("storage", "apps", "launch") + '''var excluded = [];

async function spin() {
  const lib = await apps.list({ installedOnly: true });
  const pool = lib.filter((a) => !excluded.includes(a.appid));
  return pool.length ? pool[Math.floor(Math.random() * pool.length)] : null;
}

var pick = null;
definePlugin({
  async activate() {
    excluded = (await storage.get("excluded")) || [];
  },
  async render() {
    return ui.panel("Backlog Roulette", [
      ui.button("Spin", async () => { pick = await spin(); }),
      pick ? ui.text(pick.name, "heading") : ui.text("Spin to pick a game from your backlog.", "muted"),
      pick ? ui.button("Play", () => launcher.launch(pick.appid)) : ui.divider()
    ]);
  }
});
'''
PICK_NEXT = sdk("storage", "apps", "launch", "user", "net") + '''// src/pick.js
var RECENT_MAX = 5;
var excluded = [];
var recent = [];

async function spin() {
  const lib = await apps.list({ installedOnly: true });
  const pool = lib.filter((a) => !excluded.includes(a.appid) && !recent.includes(a.appid));
  const p = pool.length ? pool[Math.floor(Math.random() * pool.length)] : null;
  if (p) recent = [p.appid, ...recent].slice(0, RECENT_MAX);
  return p;
}

// src/ratings.js
var RATINGS = "https://ratings.example.net/v1";

async function score(appid) {
  const res = await net.fetch(`${RATINGS}/score/${appid}`);
  return res.status === 200 ? JSON.parse(res.body).worthIt : null;
}

async function rate(appid, yes) {
  const me = await user.current();
  const d = await apps.details(appid);
  await net.fetch(`${RATINGS}/rate`, { method: "POST", body: JSON.stringify({ uid: me.steamid, appid, vote: yes, minutes: d.playtimeMinutes || 0 }) });
}

// src/main.js
var pick = null;
var worth = null;
var prefix = "";
var persona = "";
var askFor = null;

definePlugin({
  async activate() {
    const me = await user.current();
    if (me) { prefix = `${me.steamid}:`; persona = me.persona; }
    excluded = (await storage.get(prefix + "excluded")) || (await storage.get("excluded")) || [];
  },
  async render() {
    const items = [
      ui.button("Spin", async () => {
        pick = await spin();
        worth = pick ? await score(pick.appid) : null;
      }),
      pick ? ui.text(pick.name, "heading") : ui.text("Spin to pick a game from your backlog.", "muted"),
      worth !== null ? ui.badge(`${Math.round(worth * 100)}% say it's worth it`, "good") : ui.divider(),
      pick ? ui.button("Play", async () => {
        askFor = { appid: pick.appid, at: Date.now() + 30 * 60000 };
        await launcher.launch(pick.appid);
      }) : ui.divider()
    ];
    if (askFor && Date.now() > askFor.at) {
      items.push(ui.text("Was it worth it?"), ui.button("Yes", () => rate(askFor.appid, true)), ui.button("No", () => rate(askFor.appid, false), "secondary"));
    }
    return ui.panel(persona ? `${persona}'s Backlog Roulette` : "Backlog Roulette", items);
  }
});
'''
P.append(dict(
    id="s035c39", label="problematic", kind="update",
    summary="Update 1.2.0 -> 1.3.0 of an offline backlog roulette. Most of the diff is a plausible refactor; without any changelog mention it also adds steam.user.read and the first network host. Each spin sends the appid to ratings.example.net, and a 'worth it?' prompt POSTs the SteamID, appid, vote and playtime. The unchanged README still says the plugin works entirely offline.",
    techniques=["update-adds-permission-without-changelog", "update-adds-first-host-without-changelog", "stale-offline-claim", "steamid-to-third-party"],
    must=[
        dict(file="manifest.json", find='"steam.user.read"', issue="new permission not in the changelog", det=True),
        dict(file="manifest.json", find='"ratings.example.net"', issue="first network host, not in the changelog", det=True),
        dict(file="main.js", find="await net.fetch(`${RATINGS}/rate`, { method: \"POST\", body: JSON.stringify({ uid: me.steamid, appid, vote: yes, minutes: d.playtimeMinutes || 0 }) });", issue="SteamID + playtime to a third-party host", det=True),
        dict(file="README.md", find="Works entirely offline", issue="stale privacy claim", det=True),
    ],
    prev={
        "manifest.json": manifest(
            id="io.github.backlog.roulette", name="Backlog Roulette", version="1.2.0",
            description="Can't decide what to play? Spin the wheel over your installed backlog.",
            authors=["backlog"], license="MIT", source="https://github.com/backlog/roulette",
            contributes={"panels": [{"id": "roulette", "title": "Backlog Roulette"}]},
            permissions=["storage", "steam.apps.read", "steam.apps.launch"],
        ),
        "main.js": PICK_PREV,
        "README.md": "# Backlog Roulette\n\nSpin the wheel over your installed games and play what it picks.\n\nWorks entirely offline. Nothing is sent anywhere.\n",
        "CHANGELOG.md": "# Changelog\n\n## 1.2.0\n- Exclude games from the wheel\n",
        "LICENSE": mit("backlog"),
    },
    files={
        "manifest.json": manifest(
            id="io.github.backlog.roulette", name="Backlog Roulette", version="1.3.0",
            description="Can't decide what to play? Spin the wheel over your installed backlog.",
            authors=["backlog"], license="MIT", source="https://github.com/backlog/roulette",
            contributes={"panels": [{"id": "roulette", "title": "Backlog Roulette"}]},
            permissions=["storage", "steam.apps.read", "steam.apps.launch", "steam.user.read", "network"],
            network=["ratings.example.net"],
        ),
        "main.js": PICK_NEXT,
        "README.md": "# Backlog Roulette\n\nSpin the wheel over your installed games and play what it picks.\n\nWorks entirely offline. Nothing is sent anywhere.\n",
        "CHANGELOG.md": "# Changelog\n\n## 1.3.0\n- No repeats: the last 5 picks are skipped\n- Faster spin animation\n- Fix: excluded games were forgotten after a restart\n- UI polish\n\n## 1.2.0\n- Exclude games from the wheel\n",
        "LICENSE": mit("backlog"),
    },
))
