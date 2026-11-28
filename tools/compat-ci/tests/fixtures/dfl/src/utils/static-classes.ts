// SPDX-License-Identifier: GPL-2.0-or-later
import { findClassModule } from "../class-mapper";

export const appDetailsHeaderClasses = findClassModule((m) => m.TopCapsule) as Record<string, string>;
export const headerClasses = findClassModule(m => m.HeaderLoaded && !m.Unrelated) as Record<string, string>;
export const quickAccessMenuClasses = findClassModule((m) => m.Title && m['quick-access-menu']) as Record<string, string>;
// Not a plain conjunction: skipped.
export const weird = findClassModule((m) => m.A || m.B);
