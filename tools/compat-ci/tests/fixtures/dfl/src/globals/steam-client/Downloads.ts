// SPDX-License-Identifier: GPL-2.0-or-later
export interface Downloads {
  QueueAppUpdate(appId: number): void;
  PauseAppUpdate(appId: number): void;
}
