// Which recording's detail dialog is open (latency percentiles, validation episodes): one at a time, app-wide.
// Rows on any screen open them; `RecordingDetails.svelte` renders them.

import * as api from "../api";
import { toasts } from "../toasts/toasts.svelte";
import type { RecordedSessionInfo, ValidationEpisodeSummary } from "../types";

class RecordingDetailsState {
  latency = $state<RecordedSessionInfo | null>(null);
  /** `episodes` = the full fetch for one recording (tiny files, no paging); `selected` = the one with its detail
   *  open. A single episode skips the list (pre-selected). */
  validation = $state<{
    session: RecordedSessionInfo;
    episodes: ValidationEpisodeSummary[];
    selected: ValidationEpisodeSummary | null;
  } | null>(null);

  openLatency(s: RecordedSessionInfo) {
    this.latency = s;
  }

  async openValidation(session: RecordedSessionInfo) {
    try {
      const episodes = await api.getSessionValidationEpisodes(session.path);
      this.validation = { session, episodes, selected: episodes.length === 1 ? episodes[0] : null };
    } catch (e) {
      toasts.pushToast("error", `Could not read validation episodes: ${e}`);
    }
  }
}

export const details = new RecordingDetailsState();
