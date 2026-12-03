import React, { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import type { Result } from "@/bindings";
import { SettingContainer } from "../ui/SettingContainer";
import { PathDisplay } from "../ui/PathDisplay";

interface DirectorySettingProps {
  title: string;
  description: string;
  /** Backend command that returns the directory's path. */
  loadPath: () => Promise<Result<string, string>>;
  /** Backend command that opens the directory in the file manager. */
  open: () => Promise<Result<null, string>>;
}

/** Shows a folder's path with a button that opens it. */
export const DirectorySetting: React.FC<DirectorySettingProps> = ({
  title,
  description,
  loadPath,
  open,
}) => {
  const { t } = useTranslation();
  const [path, setPath] = useState("");
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    loadPath()
      .then((result) => {
        if (result.status === "ok") setPath(result.data);
        else setError(result.error);
      })
      .catch((err) => setError(String(err)));
  }, [loadPath]);

  const handleOpen = async () => {
    try {
      const result = await open();
      if (result.status === "error") {
        console.error(`Failed to open ${path}:`, result.error);
      }
    } catch (err) {
      console.error(`Failed to open ${path}:`, err);
    }
  };

  return (
    <SettingContainer title={title} description={description} layout="stacked">
      {error ? (
        <p className="text-xs text-red-500">
          {t("errors.loadDirectory", { error })}
        </p>
      ) : (
        <PathDisplay path={path} onOpen={handleOpen} disabled={!path} />
      )}
    </SettingContainer>
  );
};
