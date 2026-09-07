// Startup nudge when the installed opencode is older than the version
// BranchLab is tested against (`env::MIN_OPENCODE_VERSION`). Old builds still
// run plain chat, so this is a toast with a one-click upgrade, not a blocker.

import { toast } from "sonner";
import { opencodeUpgrade } from "./api";
import type { EnvReport } from "./types";

let prompted = false;

/** Show the "Update opencode to version X" toast once per launch, if needed.
 *  `recheck` re-probes the environment after a successful upgrade. */
export function promptOpencodeUpdate(
  env: EnvReport,
  recheck: () => void,
): void {
  const oc = env.opencode;
  if (prompted || !oc.found || !oc.outdated || !oc.required) return;
  prompted = true;
  toast(`Update opencode to version ${oc.required}`, {
    description: `You have ${oc.version ?? "an unknown version"}. BranchLab is tested against ${oc.required}.`,
    duration: Infinity,
    action: {
      label: "Update now",
      onClick: () =>
        toast.promise(opencodeUpgrade(), {
          loading: "Updating opencode…",
          success: (v) => {
            recheck();
            return `opencode ${v} installed`;
          },
          error: (e) =>
            `Update failed: ${String(e)}. Run \`opencode upgrade\` in a terminal.`,
        }),
    },
  });
}
