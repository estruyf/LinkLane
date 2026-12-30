import { appKey } from "../../apps";
import { useState, useCallback, useRef, useEffect } from "react";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { useTauriEvent } from "../../hooks/useTauriEvent";
import { useApps } from "../../hooks/useApps";
import { useDevices } from "../../hooks/useDevices";
import type { DeviceView, InstalledApp } from "../../types";
import AppButton from "./AppButton";
import DeviceButton from "./DeviceButton";
import UrlBar from "./UrlBar";
import { useKeyboardNav } from "./useKeyboardNav";
import { useHideOnBlur } from "./useHideOnBlur";
import { isMac } from "../../platform";

export default function PickerWindow() {
  const [url, setUrl] = useState("");
  const [noUrlMessage, setNoUrlMessage] = useState("");
  const [isResized, setIsResized] = useState(false);
  const { apps, loading: loadingApps, refetch } = useApps();
  // An app link (slack://…) opens in its own app, not in a browser.
  const isAppLink = url !== "" && !/^(https?|file):/i.test(url);
  // Undefined while LinkLane looks for it.
  const [linkApp, setLinkApp] = useState<InstalledApp | null>();
  // Counts too when the same link opens again: the app may be new.
  const [opened, setOpened] = useState(0);
  useEffect(() => {
    setLinkApp(undefined);
    if (!isAppLink) return;
    let current = true;
    invoke<InstalledApp | null>("get_link_app", { url })
      .then((app) => {
        if (current) setLinkApp(app);
      })
      .catch(() => {
        if (current) setLinkApp(null);
      });
    return () => {
      current = false;
    };
  }, [url, isAppLink, opened]);
  const findingApp = isAppLink && linkApp === undefined;
  const loading = loadingApps || findingApp;
  const visibleApps = isAppLink ? (linkApp ? [linkApp] : []) : apps.filter((app) => !app.is_hidden);
  const [focusedIndex, setFocusedIndex] = useState(0);
  const buttonRefs = useRef<(HTMLButtonElement | null)[]>([]);
  const { devices } = useDevices();
  const onlineDevices = devices?.linked.filter((d) => d.online) ?? [];
  const itemCount = visibleApps.length + onlineDevices.length;
  const [sendingTo, setSendingTo] = useState<string | null>(null);
  // "Send with port…": the device whose port field is open, and its text.
  const [portsFor, setPortsFor] = useState<string | null>(null);
  const [portsText, setPortsText] = useState("");
  // Counts the links shown, so a send that finishes after the next link
  // came in doesn't hide that picker or show its error over it.
  const shownLink = useRef(0);

  // Shows a message instead of the list for a while.
  const messageTimer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const showMessage = useCallback((message: string, ms: number, thenHide: boolean) => {
    const link = shownLink.current;
    setNoUrlMessage(message);
    clearTimeout(messageTimer.current);
    messageTimer.current = setTimeout(() => {
      if (shownLink.current !== link) return;
      setNoUrlMessage("");
      if (thenHide) getCurrentWebviewWindow().hide();
    }, ms);
  }, []);

  // Hides the picker once the link was handed over, or says why it wasn't.
  const handOver = useCallback(
    async (how: () => Promise<unknown>, failed = "") => {
      const link = shownLink.current;
      try {
        await how();
        if (shownLink.current === link) await getCurrentWebviewWindow().hide();
      } catch (err) {
        if (shownLink.current === link) showMessage(`${failed} ${err}`.trim(), 5000, false);
      }
    },
    [showMessage],
  );

  // The link being opened: a held Enter mustn't open it twice.
  const launching = useRef(-1);
  const launch = useCallback(
    async (app: InstalledApp, keys: { shiftKey: boolean; altKey: boolean }) => {
      const link = shownLink.current;
      if (!url || launching.current === link) return;
      launching.current = link;
      const args = {
        appName: app.name,
        profile: app.profile,
        url,
        isPrivate: keys.shiftKey,
        isBackground: keys.altKey,
      };
      await handOver(
        () => (isAppLink ? invoke("open_app_link", { url }) : invoke("launch_browser", args)),
        `Couldn't open it in ${app.name}.`,
      );
      if (launching.current === link) launching.current = -1;
    },
    [url, isAppLink, handOver],
  );

  // Sends the link to a linked device, whose own picker then opens.
  const sendToDevice = useCallback(
    async (device: DeviceView, ports?: number[]) => {
      if (!url || sendingTo) return;
      const link = shownLink.current;
      setSendingTo(device.id);
      await handOver(
        () => invoke("send_to_device", { id: device.id, url, ports }),
        `Couldn't open it on ${device.name}.`,
      );
      // A new link may have come in and started its own send meanwhile.
      if (shownLink.current === link) setSendingTo(null);
    },
    [url, sendingTo, handOver],
  );

  const handleUrlOpened = useCallback((payload: string) => {
    shownLink.current++;
    setOpened((n) => n + 1);
    // A send for the previous link mustn't block this one.
    setSendingTo(null);
    setPortsFor(null);
    setUrl(payload);
    setNoUrlMessage("");
    setFocusedIndex(0);
    refetch();
  }, [refetch]);

  const handleNoUrl = useCallback(() => {
    showMessage("No URL to restore. Open a link first.", 2000, true);
  }, [showMessage]);

  const handleInvalidCopiedUrl = useCallback(() => {
    showMessage("Clipboard does not contain a valid URL.", 2000, true);
  }, [showMessage]);

  // On a cold start the link that launched LinkLane arrives before this
  // window listens for `url-opened`, so ask for it once on load. A link that
  // arrives by event in the meantime is newer, so it wins.
  useEffect(() => {
    invoke<string>("get_current_url")
      .then((current) => {
        if (current) {
          setUrl((prev) => prev || current);
        }
      })
      .catch((err) => console.error("Failed to get the current URL:", err));
  }, []);

  useTauriEvent<string>("url-opened", handleUrlOpened);
  useTauriEvent("no-url-to-restore", handleNoUrl);
  useTauriEvent("invalid-copied-url", handleInvalidCopiedUrl);
  useKeyboardNav({
    apps: visibleApps,
    devices: onlineDevices,
    onLaunch: launch,
    onCopy: () => handOver(() => invoke("copy_url_to_clipboard", { url })),
    onSendToDevice: sendToDevice,
    // Without its app in the list, Enter would send the link to a device.
    url: findingApp ? "" : url,
    focusedIndex,
    setFocusedIndex,
    buttonRefs,
  });
  useHideOnBlur();

  // Fit the window to the list and URL bar. Measured rather than estimated:
  // on Windows the window frame is drawn around the whole window, so any
  // space below the content shows as an empty band.
  const contentRef = useRef<HTMLDivElement | null>(null);
  const showContent = isResized && !loading && !noUrlMessage;

  useEffect(() => {
    if (loading) {
      setIsResized(false); // Reset when loading new data
      return;
    }

    let lastHeight = 0;
    const resize = async (height: number) => {
      // 0 while the list is being replaced: not a real size.
      if (height <= 0) return;
      // Ensure minimum height of 120px (as set in tauri.conf.json)
      const windowHeight = Math.max(Math.ceil(height), 120);
      if (windowHeight !== lastHeight) {
        lastHeight = windowHeight;
        try {
          // Rust sets the size and keeps the picker centered where it put it.
          await invoke("resize_picker", { height: windowHeight });
        } catch (error) {
          console.warn("Failed to resize window:", error);
        }
      }
      setIsResized(true); // Still allow content to show even if resize fails
    };

    const content = contentRef.current;
    if (!content) {
      // First pass after loading: render the content so it can be measured.
      setIsResized(true);
      return;
    }

    const observer = new ResizeObserver(() => resize(content.offsetHeight));
    observer.observe(content);

    // The system can change the window too: macOS shrinks it when its monitor
    // is unplugged, which cuts off the URL bar.
    const refit = () => {
      if (window.innerHeight === lastHeight) return;
      lastHeight = 0;
      resize(content.offsetHeight);
    };
    window.addEventListener("resize", refit);
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", refit);
    };
  }, [loading, isResized, noUrlMessage]);

  // The list is rebuilt for every link while it is hidden, so focus and
  // scroll to the selected browser once it shows.
  useEffect(() => {
    if (!showContent) return;
    const button = buttonRefs.current[focusedIndex];
    button?.focus({ preventScroll: true });
    button?.scrollIntoView({ block: "nearest" });
    // Only when the list (re)appears; useKeyboardNav handles arrow keys.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [showContent]);

  useEffect(() => {
    if (focusedIndex >= itemCount) {
      setFocusedIndex(Math.max(itemCount - 1, 0));
    }
  }, [focusedIndex, itemCount]);

  // Re-fetch apps whenever the picker window gains focus
  useEffect(() => {
    const win = getCurrentWebviewWindow();
    let unlisten: (() => void) | undefined;

    win.onFocusChanged(({ payload: focused }) => {
      if (focused) {
        refetch();
      }
    }).then((fn) => {
      unlisten = fn;
    });

    return () => {
      unlisten?.();
    };
  }, [refetch]);

  return (
    <div
      className={`flex w-screen select-none flex-col bg-white/80 dark:bg-gray-900/95 dark:text-white min-h-full ${
        isMac ? "rounded-xl" : "rounded-lg"
      }`}
    >
      {!isResized || loading ? (
        <div className="flex flex-1 items-center justify-center">
          <div className="size-6 animate-spin rounded-full border-2 border-blue-500 border-t-transparent" />
        </div>
      ) : noUrlMessage ? (
        <div className="flex flex-1 items-center justify-center px-4">
          <p className="text-center text-sm text-gray-500 dark:text-gray-400">
            {noUrlMessage}
          </p>
        </div>
      ) : null}

      {/* Rendered (invisible) while the window is resized, so it can be measured. */}
      {!loading && !noUrlMessage && (
        <div ref={contentRef} className={showContent ? "" : "invisible absolute inset-x-0 top-0"}>
          <div
            className="picker-list px-2 pt-3 pb-1"
            style={{
              maxHeight: itemCount > 5 ? "236px" : "none", // 5 * 44px + padding
              overflowY: itemCount > 5 ? "auto" : "visible",
            }}
          >
            {visibleApps.length > 0 ? (
              visibleApps.map((app, index) => (
                <AppButton
                  key={appKey(app)}
                  app={app}
                  onLaunch={launch}
                  focused={index === focusedIndex}
                  ref={(el) => {
                    buttonRefs.current[index] = el;
                  }}
                />
              ))
            ) : (
              <p className="px-2 py-3 text-center text-sm text-gray-500 dark:text-gray-400">
                {isAppLink
                  ? "No app on this computer opens this link."
                  : "No visible browsers. Unhide one in Preferences."}
              </p>
            )}

            {onlineDevices.length > 0 && (
              <>
                <div className="mx-3 my-1 border-t border-black/10 dark:border-white/10" />
                {onlineDevices.map((device, i) => {
                  const index = visibleApps.length + i;
                  const ports = parsePorts(portsText);
                  return (
                    <div key={device.id}>
                      <DeviceButton
                        device={device}
                        focused={index === focusedIndex}
                        sending={sendingTo === device.id}
                        onSend={sendToDevice}
                        onAskPorts={
                          isAppLink
                            ? undefined
                            : (d) => {
                                setPortsText("");
                                setPortsFor(portsFor === d.id ? null : d.id);
                              }
                        }
                        ref={(el) => {
                          buttonRefs.current[index] = el;
                        }}
                      />
                      {portsFor === device.id && (
                        <div className="flex items-center gap-1.5 px-3 pb-1.5 pt-0.5">
                          <input
                            autoFocus
                            value={portsText}
                            onChange={(e) => setPortsText(e.target.value.replace(/[^\d ,]/g, ""))}
                            onKeyDown={(e) => {
                              if (e.key === "Enter" && ports) {
                                setPortsFor(null);
                                sendToDevice(device, ports);
                              } else if (e.key === "Escape") {
                                e.preventDefault();
                                setPortsFor(null);
                              }
                            }}
                            placeholder="Ports, e.g. 8400"
                            aria-label={`Ports to forward to ${device.name}`}
                            className="min-w-0 flex-1 rounded-md border border-gray-300 bg-white px-2 py-1 text-xs text-gray-800 dark:border-gray-600 dark:bg-gray-900 dark:text-gray-200"
                          />
                          <button
                            onClick={() => {
                              if (!ports) return;
                              setPortsFor(null);
                              sendToDevice(device, ports);
                            }}
                            disabled={!ports}
                            className="shrink-0 rounded-md bg-blue-500 px-2 py-1 text-xs font-medium text-white hover:bg-blue-600 disabled:opacity-50"
                            type="button"
                          >
                            Send
                          </button>
                        </div>
                      )}
                    </div>
                  );
                })}
              </>
            )}
          </div>

          <UrlBar url={url} handOver={handOver} />
        </div>
      )}
    </div>
  );
}

/** "8400, 9000" → [8400, 9000]: 1 to 4 ports from 1 to 65535, else null. */
function parsePorts(text: string): number[] | null {
  const parts = text.split(/[\s,]+/).filter(Boolean);
  const ports = parts.map(Number);
  const valid = ports.length > 0 && ports.length <= 4 && ports.every((p) => Number.isInteger(p) && p >= 1 && p <= 65535);
  return valid ? ports : null;
}
