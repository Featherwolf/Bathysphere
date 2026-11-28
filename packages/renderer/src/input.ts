// SPDX-License-Identifier: MIT
/**
 * Input (SPEC §6.6): keyboard and the Gamepad API become the renderer's buttons. A held direction
 * repeats after 400 ms, then every 50 ms (the renderer's own timer: browser key auto-repeat and
 * gamepad state are only used to know when the button is released). Letter keys act as buttons
 * only while focus is not in a text field.
 */
import { later } from "./timer.js";
import type { Button, Direction } from "./types.js";

export interface InputSink {
  dispatch(button: Button, repeat: boolean): void;
  /** The element being edited (a text field's input), if any. */
  editingInput(): HTMLInputElement | null;
  /** Leave the text field and keep focus on its stop. */
  stopEditing(): void;
  /** The renderer root (keys typed into editable elements outside it are left alone). */
  rootEl(): Element;
  active(): boolean;
}

export const REPEAT_DELAY_MS = 400;
export const REPEAT_INTERVAL_MS = 50;

const DIRECTIONS: readonly Button[] = ["up", "down", "left", "right"];

const KEYS: Record<string, Button> = {
  ArrowUp: "up",
  ArrowDown: "down",
  ArrowLeft: "left",
  ArrowRight: "right",
  Enter: "a",
  NumpadEnter: "a",
  Escape: "b",
};

const LETTERS: Record<string, Button> = { x: "x", y: "y", q: "lb", e: "rb" };

/** Standard Gamepad mapping (https://w3c.github.io/gamepad/#remapping). */
const PAD_BUTTONS: [number, Button][] = [
  [0, "a"],
  [1, "b"],
  [2, "x"],
  [3, "y"],
  [4, "lb"],
  [5, "rb"],
  [12, "up"],
  [13, "down"],
  [14, "left"],
  [15, "right"],
];

const STICK_ON = 0.55;
const STICK_OFF = 0.35;

interface Held {
  timer: ReturnType<typeof setTimeout> | null;
  sources: Set<string>;
}

export class Input {
  private held = new Map<Button, Held>();
  private cleanups: (() => void)[] = [];
  private padState = new Map<string, boolean>();
  private raf: number | null = null;
  private win: (Window & typeof globalThis) | null;

  constructor(
    private sink: InputSink,
    win: (Window & typeof globalThis) | null,
    opts: { keyboard: boolean | EventTarget; gamepad: boolean },
  ) {
    this.win = win;
    if (opts.keyboard) {
      const target: EventTarget | null = opts.keyboard === true ? win : opts.keyboard;
      if (target) {
        const down = (e: Event): void => this.onKeyDown(e as KeyboardEvent);
        const up = (e: Event): void => this.onKeyUp(e as KeyboardEvent);
        target.addEventListener("keydown", down);
        target.addEventListener("keyup", up);
        this.cleanups.push(() => {
          target.removeEventListener("keydown", down);
          target.removeEventListener("keyup", up);
        });
      }
    }
    if (win) {
      const blur = (): void => this.releaseAll();
      win.addEventListener("blur", blur);
      this.cleanups.push(() => win.removeEventListener("blur", blur));
    }
    if (opts.gamepad && win && typeof win.navigator?.getGamepads === "function") {
      const start = (): void => this.startPolling();
      win.addEventListener("gamepadconnected", start);
      this.cleanups.push(() => win.removeEventListener("gamepadconnected", start));
      try {
        if (Array.from(win.navigator.getGamepads()).some((p) => p)) this.startPolling();
      } catch {
        /* gamepads unavailable (permissions policy) */
      }
    }
  }

  destroy(): void {
    this.releaseAll();
    for (const c of this.cleanups.splice(0)) c();
    if (this.raf !== null && this.win) this.win.cancelAnimationFrame(this.raf);
    this.raf = null;
  }

  /** Press `b` from `source` (a key or pad button); a direction starts repeating. */
  down(b: Button, source = "api"): void {
    const h = this.held.get(b);
    if (h) {
      h.sources.add(source);
      return;
    }
    const held: Held = { timer: null, sources: new Set([source]) };
    this.held.set(b, held);
    this.sink.dispatch(b, false);
    if (DIRECTIONS.includes(b) && this.held.get(b) === held) {
      const tick = (): void => {
        if (this.held.get(b) !== held) return;
        this.sink.dispatch(b, true);
        if (this.held.get(b) === held) held.timer = later(tick, REPEAT_INTERVAL_MS);
      };
      held.timer = later(tick, REPEAT_DELAY_MS);
    }
  }

  up(b: Button, source = "api"): void {
    const h = this.held.get(b);
    if (!h) return;
    h.sources.delete(source);
    if (h.sources.size > 0) return;
    if (h.timer !== null) clearTimeout(h.timer);
    this.held.delete(b);
  }

  /** Forget every held button and stop its repeat (window blur, destroy). */
  releaseAll(): void {
    for (const h of this.held.values()) if (h.timer !== null) clearTimeout(h.timer);
    this.held.clear();
  }

  /**
   * Stop every repeat but keep what is held (a layer opened or closed): a button still down acts
   * again only after it is released. (Forgetting it made the next gamepad poll press it again:
   * the B that closed a popup also closed the surface, the A that opened a select picked an option.)
   */
  stopRepeats(): void {
    for (const h of this.held.values()) {
      if (h.timer !== null) clearTimeout(h.timer);
      h.timer = null;
    }
  }

  isHeld(b: Button): boolean {
    return this.held.has(b);
  }

  private onKeyDown(e: KeyboardEvent): void {
    if (!this.sink.active() || e.defaultPrevented) return;
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    const target = e.target as Element | null;
    const editing = this.sink.editingInput();
    if (editing) {
      if (target !== editing) return;
      if (e.key === "Escape") {
        e.preventDefault();
        this.sink.stopEditing();
      } else if (e.key === "Enter" || e.key === "NumpadEnter") {
        e.preventDefault();
        if (!e.repeat) this.sink.dispatch("a", false);
      } else if (e.key === "ArrowUp" || e.key === "ArrowDown") {
        e.preventDefault();
        this.sink.stopEditing();
        if (!e.repeat) this.down(KEYS[e.key]!, `key:${e.key}`);
      }
      return;
    }
    if (target && isEditable(target) && !this.sink.rootEl().contains(target)) return;
    let b: Button | undefined = KEYS[e.key];
    if (!b && e.key.length === 1) b = LETTERS[e.key.toLowerCase()];
    if (!b) return;
    e.preventDefault();
    if (e.repeat) return;
    this.down(b, `key:${e.code || e.key}`);
  }

  private onKeyUp(e: KeyboardEvent): void {
    let b: Button | undefined = KEYS[e.key];
    if (!b && e.key.length === 1) b = LETTERS[e.key.toLowerCase()];
    if (!b) return;
    this.up(b, `key:${e.code || e.key}`);
  }

  private startPolling(): void {
    const win = this.win;
    if (!win || this.raf !== null) return;
    const frame = (): void => {
      this.raf = null;
      const any = this.poll();
      if (any) this.raf = win.requestAnimationFrame(frame);
    };
    this.raf = win.requestAnimationFrame(frame);
  }

  /** Read every pad once; returns whether any pad is connected. */
  poll(): boolean {
    const win = this.win;
    if (!win) return false;
    let pads: (Gamepad | null)[] = [];
    try {
      pads = Array.from(win.navigator.getGamepads());
    } catch {
      return false;
    }
    let any = false;
    const pressed = new Map<Button, Set<string>>();
    for (const pad of pads) {
      if (!pad || !pad.connected) continue;
      any = true;
      const add = (b: Button, src: string): void => {
        let s = pressed.get(b);
        if (!s) pressed.set(b, (s = new Set()));
        s.add(`pad${pad.index}:${src}`);
      };
      if (pad.mapping === "standard" || pad.buttons.length >= 16) {
        for (const [i, b] of PAD_BUTTONS) if (pad.buttons[i]?.pressed) add(b, `b${i}`);
      }
      const ax = pad.axes[0] ?? 0;
      const ay = pad.axes[1] ?? 0;
      const stick = (key: string, value: number, neg: Direction, pos: Direction): void => {
        const wasNeg = this.padState.get(`pad${pad.index}:${key}-`) ?? false;
        const wasPos = this.padState.get(`pad${pad.index}:${key}+`) ?? false;
        const isNeg = value <= -(wasNeg ? STICK_OFF : STICK_ON);
        const isPos = value >= (wasPos ? STICK_OFF : STICK_ON);
        this.padState.set(`pad${pad.index}:${key}-`, isNeg);
        this.padState.set(`pad${pad.index}:${key}+`, isPos);
        if (isNeg) add(neg, `${key}-`);
        if (isPos) add(pos, `${key}+`);
      };
      stick("x", ax, "left", "right");
      stick("y", ay, "up", "down");
    }
    if (!this.sink.active()) return any;
    // Releases first, then presses (in mapping order).
    for (const [b, h] of [...this.held]) {
      for (const src of [...h.sources]) {
        if (src.startsWith("pad") && !pressed.get(b)?.has(src)) this.up(b, src);
      }
    }
    for (const [, b] of PAD_BUTTONS) {
      const srcs = pressed.get(b);
      if (!srcs) continue;
      for (const src of srcs) {
        const h = this.held.get(b);
        if (h?.sources.has(src)) continue;
        if (this.sink.editingInput() && b !== "b" && b !== "up" && b !== "down" && b !== "a") continue;
        if (this.sink.editingInput() && (b === "up" || b === "down")) this.sink.stopEditing();
        this.down(b, src);
      }
    }
    return any;
  }
}

function isEditable(el: Element): boolean {
  const tag = el.tagName;
  if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return true;
  return (el as HTMLElement).isContentEditable === true;
}
