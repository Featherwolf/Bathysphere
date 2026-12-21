// SPDX-License-Identifier: MIT
/** Public types of @bathysphere/renderer. */

/** The buttons of SPEC §6.6. Directions are host-reserved and never reach plugins. */
export type Button = "up" | "down" | "left" | "right" | "a" | "b" | "x" | "y" | "lb" | "rb";
export type Direction = "up" | "down" | "left" | "right";

/**
 * What the renderer asks its host (the web UI) to send to hostd. `modalId` is set for events from a
 * modal tree (`surface: "modal", id: modalId`, §8.2).
 */
export type RendererEvent =
  /** `ui.event {handler, value?}`: a plugin handler ran (button press, toggle, slider step …). */
  | { kind: "ui.event"; handler: string; value?: unknown; modalId?: string }
  /** `ui.setting {key, value}`: the user changed a host-drawn `setting` control. */
  | { kind: "ui.setting"; key: string; value: unknown; modalId?: string }
  /** `link.open {href}`: the user opened a richText link (only when links are enabled). */
  | { kind: "link.open"; href: string; modalId?: string }
  /**
   * The host Copy button of a `code` node or a Run-this-yourself step (§6.2, D-COPY-PATH): the host
   * writes `text` to the clipboard, then reports it with `copy.done {plugin}` (which starts the
   * 60 s `clipboard.write` lockout, §5.3). The renderer has shown the Copied toast.
   */
  | { kind: "copy"; text: string; modalId?: string }
  /** `dialog.answer {dialogId, value}` for a host dialog opened with `openDialog`. */
  | { kind: "dialog.answer"; dialogId: string; value: boolean | null }
  /** The user closed a modal (B): send `surface.close {surface: "modal", id: modalId}`. */
  | { kind: "modal.close"; modalId: string }
  /** A collapsible section was toggled (informational; the plugin's `onToggle` arrives as ui.event). */
  | { kind: "section.toggle"; key: string; open: boolean; modalId?: string };

/** What an image reference is used for (the host may pick a size). */
export type MediaKind = "image" | "full" | "icon" | "poster" | "thumb" | "rich";

/**
 * Turns an image reference of a delivered tree (`asset:<path>`, `data-sha256:<hex>` or an `https://`
 * URL) into a URL the browser may load: `/plugin-assets/<id>/<path>` or `/media/<id>?u=<ref>` (§8.1).
 * Return `null` to draw the placeholder. The renderer never loads a reference itself.
 */
export type MediaResolver = (ref: string, kind: MediaKind) => string | null;

/** A host-drawn setting control (§6.2 `setting`), from the plugin's manifest and current value. */
export type SettingDescriptor =
  | { type: "toggle"; label: string; value: boolean }
  | { type: "slider"; label: string; value: number; min: number; max: number; step: number }
  | { type: "select"; label: string; value: string; options: { value: string; label: string }[] }
  | { type: "text"; label: string; value: string };

/** One of the plugin's `contributes.instructions`, with hostd's `runsCode` flags (§8.2 plugins.list). */
export interface InstructionData {
  title: string;
  admin: boolean;
  steps: { text: string; command?: string; url?: string; sha256?: string; runsCode?: boolean }[];
}

/** A `dialog.open` push (§8.2), drawn by the renderer as a host dialog. */
export interface HostDialog {
  dialogId: string;
  kind: "confirm" | "details" | "openUrl" | "hardware";
  title: string;
  pluginName?: string;
  /** The modal it covers. */
  over?: string;
  body?: string;
  lines?: string[];
  ok?: string;
  cancel?: string;
  destructive?: boolean;
  url?: string;
  domain?: string;
  confirm?: boolean;
}

export type ThemeMode = "dark" | "light" | "auto";

export interface ThemeOptions {
  mode?: ThemeMode;
  /** Token overrides, e.g. `{"--bs-accent": "#ff8800"}` (names must start with `--bs-`). */
  tokens?: Record<string, string>;
  /** Multiplies every logical size (default 1). */
  scale?: number;
}

export type Theme = ThemeMode | ThemeOptions;

export interface InputOptions {
  /** Keyboard input (§6.6 keys). `true` (default) listens on the container's window. */
  keyboard?: boolean | EventTarget;
  /** Gamepad API input (standard mapping). Default true where `navigator.getGamepads` exists. */
  gamepad?: boolean;
  /** Mouse and touch (click to focus and activate). Default true. */
  pointer?: boolean;
}

/** Host strings (English defaults); `{plugin}`, `{i}`, `{n}` are filled in. */
export interface Strings {
  back: string;
  close: string;
  cancel: string;
  ok: string;
  select: string;
  choose: string;
  toggle: string;
  details: string;
  edit: string;
  done: string;
  copy: string;
  copied: string;
  open: string;
  view: string;
  expand: string;
  collapse: string;
  showMore: string;
  showLess: string;
  openLink: string;
  links: string;
  play: string;
  pause: string;
  mute: string;
  unmute: string;
  fullscreen: string;
  exitFullscreen: string;
  browse: string;
  seek: string;
  adjust: string;
  position: string;
  previewUnavailable: string;
  imageUnavailable: string;
  notAvailable: string;
  switchTab: string;
  error: string;
  errorAt: string;
  loading: string;
  admin: string;
  runsCode: string;
  runYourself: string;
  neverRuns: string;
  /** The openUrl sheet's open button: where the host opens the page (§5.3). */
  openUrl: string;
  openUrlWarning: string;
  /** The accessible name of a URL's QR code (`{url}`). */
  qrCode: string;
  from: string;
  secretField: string;
}

export interface RendererOptions {
  /** Everything the user does that the host must forward (§8.2). */
  onEvent: (event: RendererEvent) => void;
  /** B with nothing left to close: leave the surface. */
  onClose?: () => void;
  theme?: Theme;
  input?: InputOptions;
  /** The plugin's name (error card, Copy toast, dialogs). */
  pluginName?: string;
  /** Image reference resolver; without one every image draws its placeholder. */
  media?: MediaResolver;
  /**
   * Whether this renderer may play a video URL directly (the web UI plays `@steam-media` hosts,
   * §6.4). Default: no video plays and every video is its poster.
   */
  canPlayVideo?: (url: string) => boolean;
  /** `fetch` for DASH manifests and segments (default: the window's fetch). */
  dashFetch?: typeof fetch;
  /**
   * Fetches the media URLs `media` returned (hostd's `/plugin-assets/` and `/media/`) with the
   * connection's credentials (§8.1: `Authorization`, no cookie). When set, every image, icon and
   * poster is drawn from a `blob:` URL of the fetched body instead of loading the URL itself; a
   * `null` result or a rejection draws the placeholder. Leave it out where the URL loads as is
   * (shim-l3's resolver already returns `blob:` URLs).
   */
  mediaFetch?: (url: string) => Promise<Blob | null>;
  /** The plugin holds `ui.openUrl`: richText links are activatable (else plain text, §6.4). */
  linksEnabled?: boolean;
  /** Host-drawn setting controls for `setting` nodes. */
  settings?: (key: string) => SettingDescriptor | undefined;
  /** The plugin's instructions for `instructions` nodes. */
  instructions?: (id: string) => InstructionData | undefined;
  strings?: Partial<Strings>;
  /**
   * `"adopt"` (default) installs the stylesheet as a constructed stylesheet on the container's
   * document; `"none"` when the page links `renderer.css` itself.
   */
  styles?: "adopt" | "none";
  /** Focus the first stop on render (default true). */
  autoFocus?: boolean;
  /**
   * Move DOM focus to the focused stop (default true). A host that keeps DOM focus on its own
   * element (shim-l3 inside Steam's Focusable) passes false: the renderer then never sets
   * `tabindex` or calls `focus()`, and its focus is only its own state and the `bs-focused` class.
   */
  domFocus?: boolean;
}

export interface StopInfo {
  /** Stable focus identity (`k:<key>…` or `p:<path>…`), used to restore focus across re-renders. */
  id: string;
  /** Node type (or a host part such as `option`, `dialog-button`). */
  type: string;
  role: string | null;
  label: string;
  /** A readable stop (no A action). */
  readable: boolean;
}

export interface LegendEntry {
  button: Button | "lb/rb" | "dpad";
  label: string;
}

/** Introspection and input injection for tests and hosts. */
export interface TestApi {
  focusedId(): string | null;
  focused(): StopInfo | null;
  /** Focus stops of the active layer in reading order. */
  stops(): StopInfo[];
  legend(): LegendEntry[];
  /** Layer kinds, bottom first (`surface`, `modal`, `dialog`, `popup`, `fullscreen`). */
  layers(): string[];
  /** Press and release a button. */
  press(button: Button): void;
  /** Hold a button (directions repeat after 400 ms, then every 50 ms) until {@link release}. */
  hold(button: Button): void;
  release(button: Button): void;
  /** Focus a stop by id. */
  focus(id: string): boolean;
  /** The gate error of the current tree, if the error card is shown. */
  error(): { pointer: string; code: string; message: string } | null;
  /** Whether a text field is being edited. */
  editing(): boolean;
  /** Visible text of the renderer (whitespace collapsed). */
  text(): string;
}

export interface Renderer {
  /** Draw a new tree (a new surface instance): local UI state is reset and focus goes to the first stop. */
  render(tree: unknown): void;
  /** Re-render the same surface: state is kept and focus is restored by key (or path). */
  update(tree: unknown): void;
  destroy(): void;
  /** `modal.open`: draw a modal tree over the surface. */
  openModal(modalId: string, tree: unknown, pluginName?: string): void;
  /** A `tree` push for `("modal", modalId)`. */
  updateModal(modalId: string, tree: unknown): void;
  /** `modal.closed`. */
  closeModal(modalId: string): void;
  /** `dialog.open`. */
  openDialog(dialog: HostDialog): void;
  /** `dialog.closed`. */
  closeDialog(dialogId: string): void;
  /** A `toast` push: shown for `durationMs` (1,000–10,000 ms; default 4,000). */
  toast(title: string, body?: string, durationMs?: number): void;
  setTheme(theme: Theme): void;
  /** The surface is shown or hidden (pauses autoplay, §6.4). */
  setVisible(visible: boolean): void;
  /** Inject a button press (e.g. from another input source). */
  press(button: Button): void;
  readonly test: TestApi;
}
