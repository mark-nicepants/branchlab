import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
} from "react";
import {
  DEFAULTS,
  migrate,
  type LegacyPreferences,
  type Preferences,
  type WorkspacePreferences,
} from "@/lib/prefs";

export type { Preferences, WorkspacePreferences };

const STORAGE_KEY = "branchlab.prefs";

interface PrefsCtxValue {
  prefs: Preferences;
  setPref: <K extends keyof Preferences>(key: K, value: Preferences[K]) => void;
  setWorkspacePref: (
    workspaceId: string,
    update:
      | Partial<WorkspacePreferences>
      | ((prev: WorkspacePreferences) => Partial<WorkspacePreferences>),
  ) => void;
}

const PrefsCtx = createContext<PrefsCtxValue>({
  prefs: DEFAULTS,
  setPref: () => {},
  setWorkspacePref: () => {},
});

function load(): Preferences {
  try {
    const raw = JSON.parse(
      localStorage.getItem(STORAGE_KEY) || "{}",
    ) as LegacyPreferences;
    return migrate(raw, window.innerWidth);
  } catch {
    return DEFAULTS;
  }
}

export function PreferencesProvider({
  children,
}: {
  children: React.ReactNode;
}) {
  const [prefs, setPrefs] = useState<Preferences>(load);

  // Persist off the render path: a burst of writes (composer drafts on blur,
  // panel resizes, the model catalog on every chat:config) used to serialize
  // the whole blob synchronously inside the state updater, on the click's
  // critical path. Debounce, and flush on pagehide/beforeunload so a quit
  // mid-debounce loses nothing.
  useEffect(() => {
    const save = () => localStorage.setItem(STORAGE_KEY, JSON.stringify(prefs));
    const timer = setTimeout(save, 250);
    window.addEventListener("pagehide", save);
    window.addEventListener("beforeunload", save);
    return () => {
      clearTimeout(timer);
      window.removeEventListener("pagehide", save);
      window.removeEventListener("beforeunload", save);
    };
  }, [prefs]);

  const setPref = useCallback<PrefsCtxValue["setPref"]>((key, value) => {
    setPrefs((prev) => ({ ...prev, [key]: value }));
  }, []);

  const setWorkspacePref = useCallback<PrefsCtxValue["setWorkspacePref"]>(
    (workspaceId, update) => {
      setPrefs((prev) => {
        const current = prev.workspace[workspaceId] ?? {};
        const partial = typeof update === "function" ? update(current) : update;
        return {
          ...prev,
          workspace: {
            ...prev.workspace,
            [workspaceId]: { ...current, ...partial },
          },
        };
      });
    },
    [],
  );

  const value = useMemo(
    () => ({ prefs, setPref, setWorkspacePref }),
    [prefs, setPref, setWorkspacePref],
  );

  return <PrefsCtx.Provider value={value}>{children}</PrefsCtx.Provider>;
}

export function usePreferences() {
  return useContext(PrefsCtx);
}

// macOS-only: these are application names handed to the opener plugin's
// openPath (macOS `open -a`). Cross-platform support will need a different
// integration model (e.g. exec paths or freedesktop xdg-open).
export const TERMINAL_APPS = [
  "Terminal",
  "iTerm",
  "Warp",
  "Ghostty",
  "Alacritty",
  "kitty",
];
export const EDITOR_APPS = [
  "Visual Studio Code",
  "Cursor",
  "Zed",
  "Sublime Text",
  "IntelliJ IDEA",
  "WebStorm",
  "PhpStorm",
];
