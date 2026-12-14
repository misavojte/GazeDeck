// The row detail's battery line per device, worded from the listing DTO the CLI prints: pure formatting, no rule.

import { fmtSpan } from "$lib/format";
import type { RecordedSessionInfo } from "$lib/types";

/** Local clock time of a Unix stamp. */
function clockTime(unix: number): string {
  return new Date(unix * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit" });
}

/** One sentence per device with a reading or a cut journal; a complete journal without a reading says nothing (no decision rests on it).
 *  Journal not read: none for a refused format, none when the quality reasons carry the unreadable journal's sentence, else one. */
export function batteryLines(s: RecordedSessionInfo): string[] {
  if (s.journal_complete === null) return s.analysis_refusal === null && s.devices.length > 0 && !s.quality ? ["Battery readings unknown: the journal is unreadable"] : [];
  return s.devices.flatMap((d) => {
    const b = d.last_battery;
    if (!b) return s.journal_complete ? [] : [`${d.label}: Battery readings lost (journal cut short)`];
    const charging = b.charging ? ", charging" : "";
    const when = b.age_at_stop_s !== null ? `read ${fmtSpan(b.age_at_stop_s)} before stop` : `read at ${clockTime(b.wall_ts - b.age_s)}`;
    return [`${d.label}: Battery ${b.level_pct} %${charging}, ${when}`];
  });
}
