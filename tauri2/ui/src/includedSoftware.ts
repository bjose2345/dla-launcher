import type { IncludedSoftware } from "@dla-launcher/shared-ui/about";

/**
 * The programs and data the desktop packages install with the launcher.
 * Versions follow tauri2/scripts/fetch-7zip.sh, fetch-cloudflared.sh and
 * build-gamescope.sh; the name list's is the day its JMnedict was downloaded
 * (build-name-list.py). `licenseTextId` names the text the launcher compiles
 * in for the License button (tauri2/src-tauri/src/license_texts.rs).
 */
export const includedSoftware: readonly IncludedSoftware[] = [
  {
    name: "7-Zip",
    version: "26.04",
    author: "Igor Pavlov",
    licenses: "LGPL-2.1-or-later, BSD-3-Clause, BSD-2-Clause, unRAR",
    licenseTextId: "7-zip",
  },
  {
    name: "cloudflared",
    version: "2026.10.6",
    author: "Cloudflare, Inc.",
    licenses: "Apache-2.0",
    licenseTextId: "cloudflared",
  },
  {
    name: "JMnedict (trimmed name list)",
    version: "2026-10-30",
    author: "Electronic Dictionary Research and Development Group",
    licenses: "CC BY-SA 4.0",
    licenseTextId: "jmnedict",
  },
];

/** What only the Linux packages install. */
export const includedSoftwareOnLinux: readonly IncludedSoftware[] = [
  {
    name: "gamescope",
    version: "3.17.0 (commit 865a71c with seven changes)",
    author: "Valve Corporation and contributors",
    licenses: "BSD-2-Clause, BSD-3-Clause, MIT, HPND",
    licenseTextId: "gamescope",
  },
  {
    name: "xBR (the Rounded pixel art picture)",
    version: "xBR-lv2, ported to ReShade FX",
    author: "Hyllian",
    licenses: "MIT",
    licenseTextId: "xbr",
  },
  {
    name: "Anime4K (the Drawn art, clearer lines picture)",
    version: "3.2 Deblur DoG, ported to ReShade FX",
    author: "bloc97",
    licenses: "MIT",
    licenseTextId: "anime4k",
  },
];
