import { X } from "lucide-react";
import { useApp } from "../../stores/app";

export function Toasts() {
  const { toasts, dismiss } = useApp();
  return (
    <div className="toasts" role="status">
      {toasts.map((t) => (
        <div key={t.id} className={`toast ${t.kind}`}>
          <span className="selectable">{t.text}</span>
          <button className="icon" title="Fermer" onClick={() => dismiss(t.id)}><X size={14} /></button>
        </div>
      ))}
    </div>
  );
}
