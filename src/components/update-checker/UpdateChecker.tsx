import React, { useState, useEffect, useRef, useCallback } from "react";
import { useTranslation } from "react-i18next";
import { check } from "@tauri-apps/plugin-updater";
import { relaunch } from "@tauri-apps/plugin-process";
import { listen } from "@tauri-apps/api/event";
import { toast } from "sonner";
import { ProgressBar } from "../shared";
import { useSettings } from "../../hooks/useSettings";

const UpdateChecker: React.FC = () => {
  const { t } = useTranslation();
  // Update checking state
  const [isChecking, setIsChecking] = useState(false);
  const [updateAvailable, setUpdateAvailable] = useState(false);
  const [isInstalling, setIsInstalling] = useState(false);
  const [downloadProgress, setDownloadProgress] = useState(0);
  const [showUpToDate, setShowUpToDate] = useState(false);

  const { settings, isLoading } = useSettings();
  const settingsLoaded = !isLoading && settings !== null;
  const updateChecksEnabled = settings?.update_checks_enabled ?? false;

  const upToDateTimeoutRef = useRef<ReturnType<typeof setTimeout>>();
  // Guards against overlapping checks without making the callback depend on state.
  const isCheckingRef = useRef(false);
  const downloadedBytesRef = useRef(0);
  const contentLengthRef = useRef(0);

  // A manual check also shows "up to date" briefly when there is no update.
  const checkForUpdates = useCallback(async (manual: boolean) => {
    if (isCheckingRef.current) return;
    isCheckingRef.current = true;
    setIsChecking(true);

    try {
      const update = await check();
      setUpdateAvailable(update !== null);

      if (update) {
        setShowUpToDate(false);
      } else if (manual) {
        setShowUpToDate(true);
        clearTimeout(upToDateTimeoutRef.current);
        upToDateTimeoutRef.current = setTimeout(() => {
          setShowUpToDate(false);
        }, 3000);
      }
    } catch (error) {
      console.error("Failed to check for updates:", error);
    } finally {
      isCheckingRef.current = false;
      setIsChecking(false);
    }
  }, []);

  useEffect(() => {
    if (!settingsLoaded || !updateChecksEnabled) return;

    // Showing "checking" as soon as checks are enabled is the intended render.
    // eslint-disable-next-line react-hooks/set-state-in-effect
    void checkForUpdates(false);

    // The tray menu's "Check for updates" item sends this event.
    const updateUnlisten = listen("check-for-updates", () => {
      void checkForUpdates(true);
    });

    return () => {
      clearTimeout(upToDateTimeoutRef.current);
      setShowUpToDate(false);
      void updateUnlisten.then((fn) => fn());
    };
  }, [settingsLoaded, updateChecksEnabled, checkForUpdates]);

  const handleManualUpdateCheck = () => {
    void checkForUpdates(true);
  };

  const installUpdate = async () => {
    if (!updateChecksEnabled) return;
    try {
      setIsInstalling(true);
      setDownloadProgress(0);
      downloadedBytesRef.current = 0;
      contentLengthRef.current = 0;
      const update = await check();

      if (!update) {
        return;
      }

      await update.downloadAndInstall((event) => {
        switch (event.event) {
          case "Started":
            downloadedBytesRef.current = 0;
            contentLengthRef.current = event.data.contentLength ?? 0;
            break;
          case "Progress": {
            downloadedBytesRef.current += event.data.chunkLength;
            const progress =
              contentLengthRef.current > 0
                ? Math.round(
                    (downloadedBytesRef.current / contentLengthRef.current) *
                      100,
                  )
                : 0;
            setDownloadProgress(Math.min(progress, 100));
            break;
          }
        }
      });
      await relaunch();
    } catch (error) {
      console.error("Failed to install update:", error);
      toast.error(t("footer.updateFailed"));
    } finally {
      setIsInstalling(false);
      setDownloadProgress(0);
      downloadedBytesRef.current = 0;
      contentLengthRef.current = 0;
    }
  };

  // Update status functions
  const getUpdateStatusText = () => {
    if (!updateChecksEnabled) {
      return t("footer.updateCheckingDisabled");
    }
    if (isInstalling) {
      return downloadProgress > 0 && downloadProgress < 100
        ? t("footer.downloading", {
            progress: downloadProgress.toString().padStart(3),
          })
        : downloadProgress === 100
          ? t("footer.installing")
          : t("footer.preparing");
    }
    if (isChecking) return t("footer.checkingUpdates");
    if (showUpToDate) return t("footer.upToDate");
    if (updateAvailable) return t("footer.updateAvailableShort");
    return t("footer.checkForUpdates");
  };

  const isUpdateClickable =
    updateChecksEnabled &&
    !isChecking &&
    !isInstalling &&
    (updateAvailable || !showUpToDate);

  return (
    <div className="flex items-center gap-3">
      {isUpdateClickable ? (
        <button
          onClick={updateAvailable ? installUpdate : handleManualUpdateCheck}
          className={`transition-colors tabular-nums ${
            updateAvailable
              ? "text-logo-primary hover:text-logo-primary/80 font-medium"
              : "text-text/60 hover:text-text/80"
          }`}
        >
          {getUpdateStatusText()}
        </button>
      ) : (
        <span className="text-text/60 tabular-nums">
          {getUpdateStatusText()}
        </span>
      )}

      {isInstalling && downloadProgress > 0 && downloadProgress < 100 && (
        <ProgressBar
          progress={[
            {
              id: "update",
              percentage: downloadProgress,
            },
          ]}
          size="large"
        />
      )}
    </div>
  );
};

export default UpdateChecker;
