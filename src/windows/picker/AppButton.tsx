import { forwardRef } from "react";
import type { InstalledApp } from "../../types";
import { appLabel } from "../../apps";

interface Props {
  app: InstalledApp;
  onLaunch: (app: InstalledApp, keys: { shiftKey: boolean; altKey: boolean }) => void;
  focused: boolean;
}

const AppButton = forwardRef<HTMLButtonElement, Props>(
  function AppButton({ app, onLaunch, focused }, ref) {
    return (
      <button
        ref={ref}
        onClick={(e) => onLaunch(app, e)}
        className={`flex h-11 w-full items-center justify-between rounded-xl px-3 py-2 text-left text-sm focus:outline-none ${
          focused
            ? "bg-blue-500 text-white dark:bg-blue-700"
            : "hover:bg-black/10 dark:hover:bg-white/10"
        }`}
        type="button"
        tabIndex={focused ? 0 : -1}
        title={app.profile_name ? `${app.name}: ${app.profile_name}` : undefined}
      >
        <span className="flex min-w-0 items-center gap-3">
          {app.icon ? (
            <img src={app.icon} alt="" className="size-6 shrink-0" />
          ) : (
            <span className="flex size-6 shrink-0 items-center justify-center rounded-md bg-gray-200 text-xs dark:bg-gray-700">
              {app.name[0]}
            </span>
          )}
          <span className="truncate">{appLabel(app)}</span>
        </span>

        {app.hotkey && (
          <kbd className={`rounded border px-1.5 py-0.5 text-xs ${
            focused
              ? "border-blue-300 text-blue-100"
              : "border-gray-300 text-gray-500 dark:border-gray-600 dark:text-gray-400"
          }`}>
            {app.hotkey}
          </kbd>
        )}
      </button>
    );
  }
);

export default AppButton;
