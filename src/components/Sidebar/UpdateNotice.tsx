import { Download } from "lucide-react";
import { useEffect } from "react";
import { useUpdates } from "../../stores/updates";

/** Prévient discrètement qu'une nouvelle version est disponible. */
export function UpdateNotice() {
  const { available, progress, check, install } = useUpdates();
  useEffect(() => {
    const first = setTimeout(() => void check(), 5000);
    const daily = setInterval(() => void check(), 6 * 3600 * 1000);
    return () => {
      clearTimeout(first);
      clearInterval(daily);
    };
  }, [check]);
  if (!available) return null;
  return (
    <button className="update-notice" onClick={() => void install()} disabled={progress !== null} title={available.notes || undefined}>
      <Download size={15} />
      <span className="grow">
        {progress === null ? `Version ${available.version} disponible` : progress >= 1 ? "Installation…" : `Téléchargement ${Math.round(progress * 100)} %`}
      </span>
      {progress === null && <b>Installer</b>}
    </button>
  );
}
