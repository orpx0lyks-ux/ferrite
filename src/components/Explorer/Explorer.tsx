import {
  ChevronDown, ChevronRight, ChevronsDownUp, File, FilePlus, Folder, FolderOpen, FolderPlus, RefreshCw, Search,
} from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../../services/ipc";
import { dirName, isWithin, join, rebase } from "../../services/paths";
import { startPathDrag } from "../../services/pathDrag";
import { report, saveUiState, useApp } from "../../stores/app";
import { useEditor } from "../../stores/editor";
import type { Entry } from "../../types";
import { SearchPanel } from "./SearchPanel";

type Draft = { mode: "file" | "dir"; dir: string } | { mode: "rename"; path: string; dir: string };
interface Row extends Entry {
  depth: number;
}

export function Explorer() {
  const { session, expanded, fs, searchFocus, ask } = useApp();
  const id = session!.id;
  const active = useEditor((s) => s.active);
  const { openFile, onRenamed } = useEditor();
  const [dirs, setDirs] = useState<Record<string, Entry[]>>({});
  const [selected, setSelected] = useState<string | null>(null);
  const [draft, setDraft] = useState<Draft | null>(null);
  const [menu, setMenu] = useState<{ x: number; y: number; entry: Entry | null } | null>(null);
  const [searching, setSearching] = useState(false);
  const list = useRef<HTMLDivElement>(null);

  const setExpanded = (f: (e: string[]) => string[]) => {
    useApp.setState((s) => ({ expanded: f(s.expanded) }));
    saveUiState();
  };

  const load = useCallback(
    async (dir: string) => {
      try {
        const entries = await api.list(id, dir);
        setDirs((d) => ({ ...d, [dir]: entries }));
      } catch (e) {
        // Dossier disparu entre-temps : le retirer sans alarmer.
        if (!dir) return report(e);
        setDirs(({ [dir]: _, ...rest }) => rest);
        useApp.setState((s) => ({ expanded: s.expanded.filter((x) => !isWithin(x, dir)) }));
      }
    },
    [id],
  );
  const reloadAll = useCallback(() => Promise.all(["", ...useApp.getState().expanded].map(load)), [load]);
  useEffect(() => void reloadAll(), [reloadAll]);
  useEffect(() => {
    if (!fs.tick) return;
    const open = new Set(["", ...useApp.getState().expanded]);
    const touched = new Set(fs.paths.map(dirName).filter((d) => open.has(d)));
    touched.forEach((d) => void load(d));
  }, [fs, load]);
  useEffect(() => {
    if (!searchFocus) return;
    setSearching(true);
    useApp.setState({ searchFocus: 0 });
  }, [searchFocus]);
  useEffect(() => {
    if (!menu) return;
    const close = () => setMenu(null);
    window.addEventListener("mousedown", close);
    window.addEventListener("blur", close);
    return () => {
      window.removeEventListener("mousedown", close);
      window.removeEventListener("blur", close);
    };
  }, [menu]);

  const toggle = (path: string) => {
    if (expanded.includes(path)) setExpanded((e) => e.filter((x) => x !== path));
    else {
      setExpanded((e) => [...e, path]);
      void load(path);
    }
  };
  const activate = (e: Entry) => {
    setSelected(e.path);
    if (e.is_dir) toggle(e.path);
    else void openFile(e.path);
  };

  const rows: Row[] = [];
  const collect = (dir: string, depth: number) => {
    for (const e of dirs[dir] ?? []) {
      rows.push({ ...e, depth });
      if (e.is_dir && expanded.includes(e.path)) collect(e.path, depth + 1);
    }
  };
  collect("", 0);
  const current = rows.find((r) => r.path === selected) ?? null;
  const targetDir = (e: Entry | null) => (!e ? "" : e.is_dir ? e.path : dirName(e.path));

  const begin = (mode: "file" | "dir", e: Entry | null) => {
    const dir = targetDir(e);
    if (dir && !expanded.includes(dir)) toggle(dir);
    setDraft({ mode, dir });
  };
  const commit = async (raw: string) => {
    const d = draft;
    const name = raw.trim();
    setDraft(null);
    list.current?.focus();
    if (!d || !name) return;
    try {
      if (d.mode === "rename") {
        const to = join(d.dir, name);
        if (to === d.path) return;
        await api.rename(id, d.path, to);
        await onRenamed(d.path, to);
        setExpanded((e) => e.map((x) => rebase(x, d.path, to)));
        setSelected(to);
        await reloadAll();
      } else {
        const path = join(d.dir, name);
        await api.create(id, path, d.mode === "dir");
        await load(d.dir);
        setSelected(path);
        if (d.mode === "file") await openFile(path);
      }
    } catch (e) {
      report(e);
    }
  };
  const remove = async (e: Entry) => {
    const ok = await ask({
      title: `Supprimer « ${e.name} » ?`,
      body: e.is_dir ? "Le dossier et tout son contenu iront dans la corbeille." : "Le fichier ira dans la corbeille.",
      confirm: "Supprimer",
      danger: true,
    });
    if (!ok) return;
    try {
      await api.remove(id, e.path);
      const ed = useEditor.getState();
      // Un fichier modifié reste ouvert : son contenu n'existe plus que dans l'éditeur.
      ed.tabs.forEach((t) => t.kind === "file" && !t.dirty && isWithin(t.path, e.path) && ed.close(t.id));
      setExpanded((x) => x.filter((p) => !isWithin(p, e.path)));
      await load(dirName(e.path));
    } catch (err) {
      report(err);
    }
  };
  const rename = (e: Entry) => setDraft({ mode: "rename", path: e.path, dir: dirName(e.path) });

  const onKey = (ev: React.KeyboardEvent) => {
    if (ev.target !== ev.currentTarget) return;
    const i = rows.findIndex((r) => r.path === selected);
    const go = (n: number) => {
      const r = rows[Math.max(0, Math.min(rows.length - 1, n))];
      if (r) setSelected(r.path);
    };
    const keys: Record<string, () => void> = {
      ArrowDown: () => go(i + 1),
      ArrowUp: () => go(i - 1),
      ArrowRight: () => void (current?.is_dir && !expanded.includes(current.path) && toggle(current.path)),
      ArrowLeft: () => {
        if (current?.is_dir && expanded.includes(current.path)) toggle(current.path);
        else if (current && dirName(current.path)) setSelected(dirName(current.path));
      },
      Enter: () => void (current && activate(current)),
      F2: () => void (current && rename(current)),
      Delete: () => void (current && remove(current)),
    };
    if (!keys[ev.key]) return;
    ev.preventDefault();
    keys[ev.key]();
  };

  const input = (key: string, depth: number, value = "") => (
    <NameInput key={key} depth={depth} value={value} onDone={(v) => void commit(v)} />
  );
  const draftAt = draft && draft.mode !== "rename" ? draft : null;

  if (searching) return <SearchPanel onBack={() => setSearching(false)} />;
  return (
    <div className="pane">
      <div className="toolbar">
        <span className="grow ellipsis strong" title={session!.workspace}>{session!.workspace.split("\\").pop()}</span>
        <button className="icon" title="Rechercher dans le projet (Ctrl+Maj+F)" onClick={() => setSearching(true)}><Search size={15} /></button>
        <button className="icon" title="Nouveau fichier" onClick={() => begin("file", current)}><FilePlus size={15} /></button>
        <button className="icon" title="Nouveau dossier" onClick={() => begin("dir", current)}><FolderPlus size={15} /></button>
        <button className="icon" title="Actualiser" onClick={() => void reloadAll()}><RefreshCw size={15} /></button>
        <button className="icon" title="Tout réduire" onClick={() => setExpanded(() => [])}><ChevronsDownUp size={15} /></button>
      </div>
      <div
        className="scroll tree" role="tree" tabIndex={0} ref={list} onKeyDown={onKey}
        onClick={(e) => e.target === e.currentTarget && setSelected(null)}
        onContextMenu={(e) => {
          e.preventDefault();
          if (e.target === e.currentTarget) setMenu({ x: e.clientX, y: e.clientY, entry: null });
        }}
      >
        {draftAt?.dir === "" && input("draft", 0)}
        {rows.map((r) => {
          const isOpen = r.is_dir && expanded.includes(r.path);
          if (draft?.mode === "rename" && draft.path === r.path) return input(r.path, r.depth, r.name);
          return (
            <div key={r.path}>
              <div
                className={`tree-row ${r.path === selected ? "selected" : ""} ${r.path === active ? "active" : ""}`}
                role="treeitem" aria-expanded={r.is_dir ? isOpen : undefined} style={{ paddingLeft: 8 + r.depth * 14 }}
                title={`${r.path}\nGlisser dans le chat pour y citer ce ${r.is_dir ? "dossier" : "fichier"}`}
                onClick={() => activate(r)} draggable onDragStart={(e) => startPathDrag(e, r.path, r.is_dir)}
                ref={(el) => void (r.path === selected && el?.scrollIntoView({ block: "nearest" }))}
                onContextMenu={(e) => {
                  e.preventDefault();
                  setSelected(r.path);
                  setMenu({ x: e.clientX, y: e.clientY, entry: r });
                }}
              >
                {r.is_dir ? isOpen ? <ChevronDown size={13} /> : <ChevronRight size={13} /> : <i className="chevron-space" />}
                {r.is_dir ? isOpen ? <FolderOpen size={14} className="folder" /> : <Folder size={14} className="folder" /> : <File size={14} />}
                <span className="ellipsis">{r.name}</span>
              </div>
              {draftAt?.dir === r.path && input("draft", r.depth + 1)}
            </div>
          );
        })}
        {dirs[""]?.length === 0 && !draft && <p className="empty">Le dossier est vide</p>}
      </div>
      {menu && (
        <div
          className="menu" role="menu" onMouseDown={(e) => e.stopPropagation()} onClick={() => setMenu(null)}
          style={{ left: Math.min(menu.x, innerWidth - 210), top: Math.min(menu.y, innerHeight - 190) }}
        >
          <button role="menuitem" onClick={() => begin("file", menu.entry)}>Nouveau fichier</button>
          <button role="menuitem" onClick={() => begin("dir", menu.entry)}>Nouveau dossier</button>
          {menu.entry && (
            <>
              <hr />
              <button role="menuitem" onClick={() => void navigator.clipboard.writeText(menu.entry!.path)}>Copier le chemin relatif</button>
              <button role="menuitem" onClick={() => rename(menu.entry!)}>Renommer <kbd>F2</kbd></button>
              <button role="menuitem" className="danger-text" onClick={() => void remove(menu.entry!)}>Supprimer <kbd>Suppr</kbd></button>
            </>
          )}
        </div>
      )}
    </div>
  );
}

function NameInput(p: { depth: number; value: string; onDone: (v: string) => void }) {
  const done = useRef(false);
  const finish = (v: string) => {
    if (done.current) return;
    done.current = true;
    p.onDone(v);
  };
  return (
    <input
      className="tree-input" style={{ marginLeft: 26 + p.depth * 14 }} defaultValue={p.value} autoFocus aria-label="Nom"
      onFocus={(e) => {
        const dot = e.target.value.lastIndexOf(".");
        e.target.setSelectionRange(0, dot > 0 ? dot : e.target.value.length);
      }}
      onBlur={(e) => finish(e.target.value)}
      onKeyDown={(e) => {
        if (e.key === "Enter") {
          e.preventDefault();
          finish(e.currentTarget.value);
        }
        if (e.key === "Escape") finish("");
      }}
    />
  );
}
