// SPDX-License-Identifier: MIT
/**
 * `setTimeout` that never keeps a Node process alive (the headless renderer runs in tests and host
 * emulators: a gallery's dwell timer must not hold their event loop open). In browsers it is
 * plain setTimeout.
 */
export function later(fn: () => void, ms: number): ReturnType<typeof setTimeout> {
  const t = setTimeout(fn, ms);
  (t as unknown as { unref?: () => void }).unref?.();
  return t;
}
