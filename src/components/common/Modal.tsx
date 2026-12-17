import { X } from "lucide-react";
import { type ReactNode, useEffect } from "react";

export function Modal(p: { title: string; onClose: () => void; width?: number; children: ReactNode }) {
  const { onClose } = p;
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.stopPropagation();
      onClose();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [onClose]);
  return (
    <div className="overlay" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="modal" role="dialog" aria-modal="true" aria-label={p.title} style={{ width: p.width ?? 560 }}>
        <header>
          <h2>{p.title}</h2>
          <button className="icon" title="Fermer" onClick={onClose}><X size={16} /></button>
        </header>
        {p.children}
      </div>
    </div>
  );
}
