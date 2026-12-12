<!-- SPDX-License-Identifier: GPL-2.0-or-later -->
# L3 anchor packs

An anchor pack tells `packages/shim-l3` where the quarantined L3 points (SPEC §0, §7.3) find
what they need inside Steam's UI code: the Quick Access tab, the game-page section, route pages,
the library context menu and themes. Lookups are **data, not code**. shim-l3 resolves a pack at runtime over
the live page; compat-ci (`tools/compat-ci`, `l3-check`) resolves the same pack statically over a
build's files, every day, against the newest **public beta** client that SteamTracking extracts.
When Valve changes something an L3 point depends on, CI goes red while the change is still in
beta, the report says which lookup broke and proposes candidates, a maintainer edits the pack,
and `l3-check` proves the fix against the beta build before stable users get that build.

| file | what |
|---|---|
| `schema.json` | JSON Schema 2020-12 of `bathysphere.l3-anchors/1` |
| `webpack.json` | pack `steamui-webpack`: webpack builds (stable and Deck stable on 2026-11-27; beta up to CLSTAMP 11255873) |
| `vite.json` | pack `steamui-vite`: Vite (rolldown) builds (beta since CLSTAMP 11255874, 2026-11-19) |

One pack per bundler era. Both are in use at the same time for as long as stable and beta are on
different bundlers. shim-l3 picks the pack whose `appliesTo` matches the running client
(`bundler`: `webpack` if `webpackChunksteamui` exists, `vite` if the page loads module scripts;
CLSTAMP from `window.CLSTAMP` / `globalThis.CLSTAMP`). No matching pack: L3 is `unavailable`.

## Format

```jsonc
{
  "$schema": "https://raw.githubusercontent.com/Featherwolf/bathysphere/main/packages/shim-l3/anchors/schema.json",
  "schema": "bathysphere.l3-anchors/1",
  "id": "steamui-vite",                  // stable per era
  "version": 1,                          // +1 on every change
  "appliesTo": {"bundler": "vite"},      // optional minClstamp / maxClstamp, inclusive
  "description": "...",
  "verified": [{"clstamp": "11272995", "commit": "<SteamTracking commit>", "date": "..."}],
  "points": {
    "gamePageSection": {"description": "...", "lookups": ["core.react", "gamePage.overview", "..."]},
    "quickAccessTab": {...}, "route": {...}, "libraryContextMenu": {...}, "themes": {...}
  },
  "lookups": [
    {"id": "gamePage.overview", "kind": "component", "eras": ["webpack", "vite"], "cardinality": "one",
     "reach": "live", "description": "what it finds and why",
     "find": {"strings": ["AppDetailsTabsActive"], "props": ["fnOnCancelFromTabHeader", "overview"]}}
  ]
}
```

- `appliesTo.bundler` is what selects a pack. The seed packs set no CLSTAMP bounds: stable and beta
  are built from different branches, so a stable webpack build made after the beta's Vite switch
  can have a higher CLSTAMP than the first Vite build. Use bounds only for a pack that must not
  load on builds before or after a known change.
- A pack is self-describing and self-contained: no references to other files, so it can be
  delivered on its own (later as a signed catalog target, SPEC §9.1). A device keeps the highest
  `version` of an `id` it has; it never loads a pack whose `appliesTo` does not match.
- Every lookup is used by at least one point, and a point lists every lookup its lookups depend
  on (`in`, `component`). When a lookup does not resolve, every point that lists it pauses
  (`l3.health {point, ok: false}`) and its surfaces fall back to L1; the other points keep working.
  The `elements` point is the exception (SPEC §7.3): a lookup of it that does not resolve pauses
  nothing, its component draws as a `div` with its children and its class map's tokens stay as
  written, and health names them. A pack leaves out an `elements` lookup its era cannot resolve.
  Step 4a keeps the point out of the shipped packs: `test/elements-point.json` holds it for the
  tests, which verify it on Steam's real UI code as they do the shipped packs
  (`test/steamui.test.ts`, with compat-ci's `l3-check` on the packs with it); hostd keeps it paused
  when a developer pack was handed to shim-l3, until step 4b.
- `id`s stay the same across packs when the purpose is the same (`gamePage.anchor` is the game-page
  anchor in both eras). compat-ci uses that to check whether a broken lookup's candidates point at
  what the next era's pack uses.
- `cardinality` is always `"one"`: exactly one match, or the lookup fails. Zero matches is
  `missing`; several is `ambiguous`, never "take the first".
- The four standard points are required. `route` (route pages) is optional: a pack without it
  pauses the route point, and route pages open in Home.
- `eras` says which bundler eras a lookup is written for. A lookup written for both may sit in both
  packs unchanged.

### Markers

Code lookups match **tokens, never raw text**, so formatting, quoting and minification do not
matter (SteamTracking's files are reformatted; the client runs minified code; Vite's minifier
writes `` `x` `` where webpack's wrote `"x"`):

- `strings`: a string literal, or a text segment of a template literal, whose *decoded* value
  equals the marker (`"QuickAccess-Menu"`, `'QuickAccess-Menu'`, `` `QuickAccess-Menu` `` and
  `"Quick\x41ccess-Menu"` are the same marker);
- `contains`: such a value contains the marker (for messages with substitutions);
- `props`: an identifier or property-name token equal to the marker. Minifiers rename local
  variables but keep property names, so markers are property names (`fnOnCancelFromTabHeader`),
  method names and string values, never short local names;
- `notStrings`, `notProps`: none of these may occur.

Nothing from a pack is compiled into a regular expression or evaluated. Strings from Steam are
compared, never executed.

## Lookup kinds, and how each resolves in both places

Static resolution is compat-ci's (`bathys_compat/l3check.py`) over a build's `steamui/*.js` and
`*.css` (minus localization). Runtime resolution is shim-l3's over the live `SharedJSContext`
page. They follow the same rules; where the runtime can see something the static pass cannot, the
rule says what is counted, and the self-tests (SPEC §7.3) catch the rest.

**Units** are what `module` matches and what `component`/`export` bindings live in:
- webpack: one module factory (`12345: (e, t, n) => {...}` in a chunk's module map). Runtime: the
  factories in `__webpack_require__.m`, reached by pushing a probe chunk onto
  `webpackChunksteamui` (as @decky/ui 4 did), and their exports through `__webpack_require__(id)`.
- Vite: one ES module chunk file. Runtime: the chunks the page loads (`script[type=module]`,
  `link[rel=modulepreload]`, each chunk's `__vite__mapDeps` list) and their exports through
  `import(<the same URL>)` (already evaluated, so nothing runs again), including the values of
  exported rolldown CommonJS wrappers (`require_react`, react-dom/client's wrapper), which are
  called to get their module's exports. Page code cannot read a chunk's module scope, and SPEC v1.1
  gives hostd no op to read it for shim-l3 (`[[Scopes]]` reading waits for v1.2).

**Reach** (`component`, `export`): `module` means shim-l3 takes the value from the module system:
webpack, the binding is exported (`n.d(t, {a: () => X})`, `module.exports`, or an alias
`let j = X` that is exported); Vite, it is exported, or its CommonJS module is returned by an
exported wrapper. `live` means shim-l3 meets the value in the live page instead (a fiber's `type`,
a node's prototype), so no export is needed. compat-ci reports a Vite binding that is neither as
reach `scope` (module scope only): give such a lookup `reach: live` (the Vite pack does for
`qam.browserView` and `qam.embedded`), or point it at an exported wrapper. A `reach: module`
lookup that shim-l3 can only match on the live page anyway is used that way (`via:
live-fallback`) and makes the resolver report degraded.

| kind | finds | static (compat-ci) | runtime (shim-l3) |
|---|---|---|---|
| `module` | a unit | a unit whose code holds every marker | `String(factory)` (webpack) / the chunk's source text fetched from its own URL (Vite), tokenised the same way |
| `component` | a function or class | a top-level binding of a unit (function, class, or a wrapper call such as `memo(function...)`) whose source holds every marker; `types` restricts it; `in` restricts it to the unit a `module` lookup found | `reach: module`: the unit's exports whose `toString()` (or `.type`, `.render`, `.prototype.render` of a wrapper) holds every marker. `reach: live`: a fiber in the page whose `type` (or `type.type`/`type.render`) source holds every marker |
| `export` | a value by shape | `type: class`: a top-level class whose body declares every `members` name (methods, accessors, fields, static members); `type: object`: an object literal with those keys, or a CommonJS module that assigns them to its exports (webpack factory's `exports`, Vite's `__commonJS` wrapper) | `type: class`: a function value that has every member itself, as an own static or an own member of its `prototype` (a subclass that inherits them is another class and does not match); a live instance may inherit them. `type: object`: an object value with every key. Same reach rules. Members added at runtime count at runtime only; pick declared members |
| `cssClass` | a class name | `classMap`: an object literal with every `keys` key and none of `notKeys`, string values, reachable as an export; the result is the value of `key`, or without `key` (only in a lookup whose id starts with `classes.`) the whole map (maps with the same entries are one; several distinct ones, a CSS module's rules bundled into several modules, merge into one whose keys hold each map's value, and compat-ci lists the others under `merged`). `cssModule`: `value` must equal Steam's hash of `file` + `name` and appear in a stylesheet selector (or, unstyled, as a string in code). `global`: a readable class in a stylesheet selector | `classMap`: an exported object with those keys (@decky/ui's `findClassModule`), the value of `key` or the whole map. `cssModule` and `global`: the class appears in a selector of `document.styleSheets` (`value` is used as is; shim-l3 need not hash) |
| `route` | a route path | a string literal equal to `path`, or a template literal that folds to it: template text, `${x ?? "default"}`, `${NAME}` bound to a string, `${fn(x)}` bound to `(x) => \`...\``, nearest definition in the same unit | the main window's `location.pathname` matches the pattern (`:param` is one non-empty segment) while a game page is open (route watch, SPEC §7) |
| `domAnchor` | where the host element goes | inside the `component` lookup's binding, exactly one object key `prop` (a JSX/`jsx()` props object) | in the component's fiber subtree, the fiber whose `memoizedProps` has own key `prop`; its nearest host ancestor (an `Element`) is the anchor; `place` is `before`/`after`/`prepend`/`append` relative to it; only an anchor with `offsetParent !== null` counts (Steam keeps old pages mounted) |

### Vite class names

Since the Vite switch, Steam's CSS-module class names are
`base64url(xxh64("<file>\0<name>"))` (big-endian digest), cut to 11 characters, `_` replaced by
`-`, `_` prepended when it starts with a digit, `-` appended. They depend only on the style file's
path and the class name, so a `cssModule` lookup keeps working across builds until Valve renames
or moves the file or the class. `file` is relative to the client's project folder, with `../` for
code outside it (`../shared/js/ui/gamepadui/scrollfade.module.scss`). compat-ci checks that
`value` is the hash of `file` and `name`. SteamTracking's `tools/chunk_names.ts` lists many real
style paths; the game-page one used here, `src/js/steampal/basicappdetailssectionstyler.module.scss`,
is not in it (found by hashing candidate paths until both `AppDetailsContainer` and
`AppDetailsRoot` matched the build).

## Fixing a break

The daily compat-ci job runs `l3-check` with both packs against the newest beta build:

```
cd tools/compat-ci
python3 -m bathys_compat l3-check --steamtracking <clone> --pack ../../packages/shim-l3/anchors/webpack.json \
    --pack ../../packages/shim-l3/anchors/vite.json --json l3.json --markdown l3.md
```

Exit 0: every lookup of the pack that applies resolves. Exit 1: a lookup is ambiguous, missing or
blocked, or no pack applies (L3 would be `unavailable`). Exit 2: the check could not run.

For each broken lookup the report lists the matches (ambiguous) or ranked candidates (missing)
with file, line and snippet, and a suggested `find` where it can: the same markers now in another
binding, a binding that says most of the same strings as the old one did in the pack's last
`verified` build, a class map with a renamed key, a class whose CSS rules look like the old
class's, the same class name hashed from another known style file, a route with a similar shape.
Edit the pack, bump `version`, run `l3-check` until it passes against the beta build, add the build
to `verified`, and open a PR. `l3-replay` shows how a pack would have fared over past builds.
