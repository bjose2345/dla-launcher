import { describe, expect, it } from "vitest";

import {
  catalogProfileMessageKey,
  evidenceReasonMessageKey,
  generationKindMessageKey,
  launchActionMessageKey,
  mediaTypeMessageKey,
  platformMessageKey,
} from "./domainLabels";

describe("domain label localization", () => {
  it("maps stable backend values to message keys", () => {
    expect(platformMessageKey("linux")).toBe("domain.platform.linux");
    expect(mediaTypeMessageKey("audio")).toBe("domain.media.audio");
    expect(launchActionMessageKey("play_audio")).toBe("domain.action.playAudio");
    expect(catalogProfileMessageKey("full")).toBe("domain.profile.full");
    expect(generationKindMessageKey("imported")).toBe("domain.generation.imported");
    expect(evidenceReasonMessageKey("archive_sha256_match"))
      .toBe("domain.evidence.archiveHashMatch");
  });

  it("uses deliberate localized labels for unknown stable values", () => {
    expect(platformMessageKey("plan9")).toBe("domain.platform.unknown");
    expect(evidenceReasonMessageKey("future_reason")).toBe("domain.evidence.observed");
  });
});
