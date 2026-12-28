import { invoke } from "@tauri-apps/api/core";
import { useCallback, useEffect, useState } from "react";
import { useTauriEvent } from "../../hooks/useTauriEvent";
import { isMac } from "../../platform";
import type { LinkPrefix } from "../../types";

const button = "shrink-0 rounded-md px-3 py-1.5 text-sm font-medium disabled:opacity-50";
const primary = `${button} bg-blue-500 text-white hover:bg-blue-600 active:bg-blue-700`;
const secondary = `${button} bg-gray-100 hover:bg-gray-200 dark:bg-gray-700 dark:hover:bg-gray-600`;

/** The link prefixes (`slack://`) LinkLane catches. */
export default function AppLinksSection({ visible }: { visible: boolean }) {
  const [prefixes, setPrefixes] = useState<LinkPrefix[]>([]);
  const [text, setText] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);

  const refresh = useCallback(() => {
    invoke<LinkPrefix[]>("get_link_prefixes").then(setPrefixes).catch(() => {});
  }, []);
  useTauriEvent("link-prefixes-changed", refresh);
  // Also when coming back from Settings, where LinkLane is chosen for a prefix.
  useEffect(() => {
    if (!visible) return;
    refresh();
    window.addEventListener("focus", refresh);
    return () => window.removeEventListener("focus", refresh);
  }, [visible, refresh]);

  const change = async (command: string, args: Record<string, string>) => {
    if (busy) return false;
    setBusy(true);
    setError("");
    try {
      await invoke(command, args);
      return true;
    } catch (err) {
      setError(String(err));
      return false;
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="py-4">
      <p className="text-sm font-medium">App links</p>
      <p className="mt-0.5 text-xs text-gray-500 dark:text-gray-400">
        Links that open an app, such as slack://. Add their start here and the picker asks where to open them: in the app
        on this computer or on a linked one. For signing in here to an app on another computer. Add it on both.
      </p>
      {prefixes.length > 0 && (
        <ul className="mt-3 space-y-2">
          {prefixes.map((prefix) => (
            <li key={prefix.scheme}>
              <div className="flex items-center justify-between gap-2">
                <span className="min-w-0 break-words text-sm">
                  {prefix.scheme}://{" "}
                  <span className="text-xs text-gray-500 dark:text-gray-400">
                    {prefix.app_name ?? "no app on this computer"}
                  </span>
                </span>
                <button
                  onClick={() => change("remove_link_prefix", { scheme: prefix.scheme })}
                  className={secondary}
                  type="button"
                  aria-label={`Remove ${prefix.scheme}://`}
                >
                  Remove
                </button>
              </div>
              {!prefix.active && (
                <p className="mt-1 text-xs text-amber-700 dark:text-amber-400">
                  {isMac ? (
                    "These links don't come to LinkLane now. Remove it and add it again."
                  ) : (
                    <>
                      Windows doesn't send these to LinkLane yet. Choose LinkLane when it asks, or{" "}
                      {/* On Windows this only opens LinkLane's page in Settings. */}
                      <button
                        onClick={() => invoke("set_as_default_browser").catch(() => {})}
                        className="underline"
                        type="button"
                      >
                        in Settings
                      </button>
                      .
                    </>
                  )}
                </p>
              )}
            </li>
          ))}
        </ul>
      )}
      <form
        className="mt-3 flex gap-2"
        onSubmit={async (e) => {
          e.preventDefault();
          if (await change("add_link_prefix", { prefix: text })) setText("");
        }}
      >
        <input
          value={text}
          onChange={(e) => setText(e.target.value)}
          placeholder="slack://"
          aria-label="Start of the app link"
          spellCheck={false}
          className="min-w-0 flex-1 rounded-md border border-gray-300 bg-white px-2 py-1.5 text-sm dark:border-gray-600 dark:bg-gray-800"
        />
        <button className={primary} disabled={busy || !text.trim()} type="submit">
          Add
        </button>
      </form>
      {error && <p className="mt-2 text-xs text-red-600 dark:text-red-400">{error}</p>}
    </div>
  );
}
