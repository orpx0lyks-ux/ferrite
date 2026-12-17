import { ChevronDown, Plus, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { useApp } from "../../stores/app";
import { instances, useTerminals } from "../../stores/terminals";
import type { Shell } from "../../types";

export function Terminals() {
  const session = useApp((s) => s.session!.id);
  const preferred = useApp((s) => s.settings?.default_shell ?? "powershell");
  const { tabs, active, create, close, activate } = useTerminals();
  const [menu, setMenu] = useState(false);
  const mine = tabs.filter((t) => t.session === session);
  const current = active[session];
  const open = (s: Shell) => {
    setMenu(false);
    void create(s);
  };
  // Premier affichage : un terminal prêt à l'emploi.
  const started = useRef(false);
  useEffect(() => {
    if (started.current) return;
    started.current = true;
    if (!useTerminals.getState().tabs.some((t) => t.session === session)) void create(preferred);
  }, [create, preferred, session]);

  return (
    <div className="pane">
      <div className="subtabs">
        <div className="subtabs-scroll" role="tablist">
          {mine.map((t) => (
            <div key={t.key} role="tab" aria-selected={t.key === current} className="subtab" onMouseDown={(e) => e.button === 0 && activate(session, t.key)}>
              <span className={t.exit !== null ? "muted" : ""}>{t.title}</span>
              <button className="icon" title="Fermer le terminal" onMouseDown={(e) => e.stopPropagation()} onClick={() => close(t.key)}><X size={12} /></button>
            </div>
          ))}
        </div>
        <button className="icon" title="Nouveau terminal" onClick={() => open(preferred)}><Plus size={15} /></button>
        <button className="icon" title="Choisir l'interpréteur" onClick={() => setMenu(!menu)} onBlur={() => setTimeout(() => setMenu(false), 150)}>
          <ChevronDown size={14} />
        </button>
        {menu && (
          <div className="menu anchored" role="menu">
            <button role="menuitem" onClick={() => open("powershell")}>PowerShell</button>
            <button role="menuitem" onClick={() => open("cmd")}>CMD</button>
          </div>
        )}
      </div>
      {current ? <Host key={current} id={current} /> : <p className="empty">Aucun terminal ouvert</p>}
    </div>
  );
}

function Host({ id }: { id: string }) {
  const ref = useRef<HTMLDivElement>(null);
  const fontSize = useApp((s) => s.settings?.font_size ?? 13);
  useEffect(() => {
    const inst = instances.get(id);
    const el = ref.current;
    if (!inst || !el) return;
    el.appendChild(inst.element);
    if (!inst.term.element) inst.term.open(inst.element);
    inst.term.options.fontSize = fontSize;
    const fit = () => {
      if (el.clientWidth > 40 && el.clientHeight > 40) inst.fit.fit();
    };
    fit();
    inst.term.focus();
    let frame = 0;
    const observer = new ResizeObserver(() => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(fit);
    });
    observer.observe(el);
    return () => {
      observer.disconnect();
      cancelAnimationFrame(frame);
      inst.element.remove();
    };
  }, [id, fontSize]);
  return <div className="terminal" ref={ref} />;
}
