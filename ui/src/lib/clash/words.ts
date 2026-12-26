// SPDX-License-Identifier: AGPL-3.0-or-later

// Who wrote an answer, and when: "This device · Today at 09:14", "Sam · iPhone · 19 Sep at 12:02".
// Only "Someone" where the page's history doesn't show whose words the line is.

import type { ClashAnswer } from "../../core/types";
import { versionTime } from "../history/words";
import { t } from "../i18n/i18n";

export function writtenBy(answer: ClashAnswer, now = new Date(), tz?: string): string {
  const a = answer.author;
  if (!a) return [t("Someone"), answer.at ? versionTime(answer.at, now, tz) : null].filter(Boolean).join(" · ");
  const device = a.device === "This device" ? t("This device") : a.device;
  // Your own devices need no name; someone else's do.
  const who = a.agent ? [a.agent] : !a.you ? [a.name, device] : [device ?? t("Another device")];
  return [...who, answer.at ? versionTime(answer.at, now, tz) : null].filter(Boolean).join(" · ");
}
