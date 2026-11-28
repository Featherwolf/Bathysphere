// SPDX-License-Identifier: MIT
/** A sample delivered panel (a performance plugin with a store-page section) for the browser tests and screenshots. */

const steam = (name: string): string => `https://shared.akamai.steamstatic.com/store_item_assets/${name}`;

export function sample(opts: { video?: boolean } = {}): Record<string, unknown> {
  return {
    type: "panel",
    title: "Performance",
    children: [
      { type: "callout", key: "warn", tone: "warn", title: "Plugged in", text: "Higher limits are available while the charger is connected.", focusStop: true },
      {
        type: "section",
        key: "power",
        title: "Power",
        subtitle: "Applies to the running game",
        children: [
          {
            type: "row",
            key: "actions",
            gap: 2,
            children: [
              { type: "button", key: "apply", label: "Apply", icon: "check", variant: "primary", onClick: "h:1", actionLabel: "Apply now" },
              { type: "button", key: "reset", label: "Reset", icon: "refresh", onClick: "h:2", actions: { secondary: { label: "Factory", handler: "h:3" } } },
              { type: "button", key: "stop", label: "Stop", icon: "stop", variant: "danger", onClick: "h:4", details: { title: "Stop", body: "Stops every limit this plugin set.", lines: ["TDP", "Fan curve"] } },
            ],
          },
          { type: "toggle", key: "fan", label: "Fan control", description: "Use the custom fan curve", value: true, onChange: "h:5" },
          {
            type: "slider",
            key: "tdp",
            label: "TDP limit",
            min: 3,
            max: 30,
            step: 1,
            value: 15,
            valueLabel: "15 W",
            notches: [
              { value: 3, label: "3 W" },
              { value: 15, label: "15 W" },
              { value: 30, label: "30 W" },
            ],
            onChange: "h:6",
          },
          {
            type: "select",
            key: "profile",
            label: "Profile",
            value: "balanced",
            options: [
              { value: "quiet", label: "Quiet" },
              { value: "balanced", label: "Balanced" },
              { value: "turbo", label: "Turbo" },
            ],
            onChange: "h:7",
          },
          { type: "progress", key: "batt", value: 0.62, label: "Battery 62%", tone: "good" },
        ],
      },
      {
        type: "section",
        key: "store",
        title: "Store page",
        collapsible: true,
        children: [
          {
            type: "mediaGallery",
            key: "gallery",
            dwellMs: 60000,
            items: [
              { kind: "image", key: "s1", thumb: steam("hero.jpg"), full: steam("hero.jpg"), title: "Screenshot 1" },
              ...(opts.video ? [{ kind: "video", key: "t1", thumb: steam("poster.jpg"), poster: steam("poster.jpg"), sources: [{ url: "https://video.example.test/clip.webm", type: "video/webm" }], title: "Trailer" }] : []),
              { kind: "image", key: "s2", thumb: steam("shot1.jpg"), full: steam("shot1.jpg"), title: "Screenshot 2" },
              { kind: "image", key: "s3", thumb: steam("shot2.jpg"), full: steam("shot2.jpg"), title: "Screenshot 3" },
            ],
            onIndexChange: "h:8",
          },
          {
            type: "chips",
            key: "filter",
            value: "all",
            options: [
              { value: "all", label: "All" },
              { value: "news", label: "News" },
              { value: "patch", label: "Patches" },
            ],
            onChange: "h:9",
          },
          {
            type: "richText",
            key: "about",
            chunk: 240,
            clamp: 4,
            doc: {
              v: 1,
              blocks: [
                { t: "h", level: 2, inl: [{ t: "text", s: "Patch 7.37" }] },
                {
                  t: "p",
                  inl: [
                    { t: "text", s: "A new hero joins the roster and " },
                    { t: "text", s: "matchmaking", b: true },
                    { t: "text", s: " now prefers players in your region. Read the " },
                    { t: "a", href: "https://store.steampowered.com/news/", inl: [{ t: "text", s: "full notes" }] },
                    { t: "text", s: " for every balance change." },
                  ],
                },
                { t: "ul", items: [[{ t: "p", inl: [{ t: "text", s: "Faster load times on handhelds" }] }], [{ t: "p", inl: [{ t: "text", s: "Controller glyphs follow your device" }] }]] },
                { t: "p", inl: [{ t: "text", s: "Known issue: the shop can show prices in the wrong currency until a restart." }] },
              ],
            },
          },
        ],
      },
      {
        type: "tabs",
        key: "tabs",
        tabs: [
          { id: "games", label: "Games" },
          { id: "logs", label: "Logs" },
          { id: "about", label: "About" },
        ],
        value: "games",
        onChange: "h:10",
        children: [
          {
            type: "list",
            key: "games",
            children: [
              { type: "listItem", key: "g1", label: "Dota 2", description: "Last played Nov 27, 2026", icon: "gamepad", trailing: "12 W", onClick: "h:11", actionLabel: "Edit" },
              { type: "listItem", key: "g2", label: "Hades II", description: "Custom fan curve", icon: "fan", trailing: "9 W", tone: "good", onClick: "h:12" },
              { type: "listItem", key: "g3", label: "Cyberpunk 2077", description: "Throttled at 30 W", icon: "warning", trailing: "30 W", tone: "warn", onClick: "h:13", details: { title: "Throttling", body: "The APU reached its thermal limit 4 times." } },
            ],
          },
        ],
      },
      {
        type: "card",
        key: "card",
        tone: "good",
        onClick: "h:14",
        actionLabel: "Open",
        clampLines: 4,
        children: [
          { type: "text", variant: "heading", icon: "news", text: "Weekly report" },
          { type: "text", text: "Average power 11.4 W, battery wear 3%." },
          { type: "tags", items: ["Battery", "Thermals", "Weekly"] },
          { type: "field", label: "Battery health", value: "97%" },
        ],
      },
      { type: "code", key: "cmd", text: "upower --dump | grep energy" },
      { type: "textField", key: "token", label: "API token", value: "", placeholder: "Paste your token", secret: true, onSubmit: "h:15" },
      { type: "skeleton", key: "sk", shape: "lines", count: 2 },
    ],
  };
}
