// SPDX-License-Identifier: GPL-2.0-or-later
/**
 * The bundle's first module (imported before anything else in main.ts): move `?token=` into
 * sessionStorage and strip it from the address bar before the app makes any request (§8.1).
 */
import { captureToken, type TokenEnv } from "./api/token.js";

function storage(kind: "sessionStorage" | "localStorage"): Storage | null {
  try {
    return window[kind];
  } catch {
    return null;
  }
}

export const tokenEnv: TokenEnv = {
  location: window.location,
  history: window.history,
  sessionStorage: storage("sessionStorage"),
  localStorage: storage("localStorage"),
};

captureToken(tokenEnv);
