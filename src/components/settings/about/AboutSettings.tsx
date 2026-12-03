import React, { useState, useEffect } from "react";
import { useTranslation } from "react-i18next";
import { getVersion } from "@tauri-apps/api/app";
import { openUrl } from "@tauri-apps/plugin-opener";
import { commands } from "@/bindings";
import { SettingsGroup } from "../../ui/SettingsGroup";
import { SettingContainer } from "../../ui/SettingContainer";
import { Button } from "../../ui/Button";
import { DirectorySetting } from "../DirectorySetting";

export const AboutSettings: React.FC = () => {
  const { t } = useTranslation();
  const [version, setVersion] = useState("");

  useEffect(() => {
    const fetchVersion = async () => {
      try {
        const appVersion = await getVersion();
        setVersion(appVersion);
      } catch (error) {
        console.error("Failed to get app version:", error);
      }
    };

    fetchVersion();
  }, []);

  return (
    <div className="max-w-3xl w-full mx-auto space-y-6">
      <SettingsGroup title={t("settings.about.title")}>
        <SettingContainer
          title={t("settings.about.version.title")}
          description={t("settings.about.version.description")}
        >
          {/* eslint-disable-next-line i18next/no-literal-string */}
          {version && <span className="text-sm font-mono">v{version}</span>}
        </SettingContainer>

        <SettingContainer
          title={t("settings.about.sourceCode.title")}
          description={t("settings.about.sourceCode.description")}
        >
          <Button
            variant="primary"
            size="md"
            onClick={() => openUrl("https://github.com/rishiskhare/parrot")}
          >
            {t("settings.about.sourceCode.button")}
          </Button>
        </SettingContainer>

        <DirectorySetting
          title={t("settings.about.appDataDirectory.title")}
          description={t("settings.about.appDataDirectory.description")}
          loadPath={commands.getAppDirPath}
          open={commands.openAppDataDir}
        />
        <DirectorySetting
          title={t("settings.debug.logDirectory.title")}
          description={t("settings.debug.logDirectory.description")}
          loadPath={commands.getLogDirPath}
          open={commands.openLogDir}
        />
      </SettingsGroup>

      <SettingsGroup title={t("settings.about.acknowledgments.title")}>
        <SettingContainer
          title={t("settings.about.acknowledgments.handy.title")}
          description={t("settings.about.acknowledgments.handy.description")}
          layout="stacked"
        >
          <div className="text-sm text-mid-gray">
            {t("settings.about.acknowledgments.handy.details")}
          </div>
        </SettingContainer>
      </SettingsGroup>
    </div>
  );
};
