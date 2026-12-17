import { ArrowLeft, CaseSensitive, Regex, WholeWord } from "lucide-react";
import { useEffect, useState } from "react";
import { api, errorOf } from "../../services/ipc";
import { baseName, dirName } from "../../services/paths";
import { useApp } from "../../stores/app";
import { useEditor } from "../../stores/editor";
import type { SearchMatch, SearchOptions } from "../../types";

const FLAGS = [
  ["case_sensitive", "Respecter la casse", CaseSensitive],
  ["whole_word", "Mot entier", WholeWord],
  ["regex", "Expression régulière", Regex],
] as const;

// Conservé quand on quitte le panneau puis qu'on y revient.
let last: { query: string; options: SearchOptions } = {
  query: "", options: { regex: false, case_sensitive: false, whole_word: false, glob: null },
};

export function SearchPanel({ onBack }: { onBack: () => void }) {
  const session = useApp((s) => s.session!.id);
  const openFile = useEditor((s) => s.openFile);
  const [query, setQuery] = useState(last.query);
  const [options, setOptions] = useState(last.options);
  const [result, setResult] = useState<{ matches: SearchMatch[]; truncated: boolean } | null>(null);
  const [error, setError] = useState("");
  useEffect(() => {
    last = { query, options };
    let live = true;
    const t = setTimeout(async () => {
      try {
        const r = query ? await api.search(session, query, options) : null;
        if (!live) return;
        setResult(r);
        setError("");
      } catch (e) {
        if (live) setError(errorOf(e).message);
      }
    }, 250);
    return () => {
      live = false;
      clearTimeout(t);
    };
  }, [query, options, session]);
  const groups = Map.groupBy(result?.matches ?? [], (m) => m.path);
  return (
    <div className="pane">
      <div className="toolbar">
        <button className="icon" title="Retour à l'arborescence" onClick={onBack}><ArrowLeft size={15} /></button>
        <span className="grow strong">Recherche dans le projet</span>
      </div>
      <div className="search-form">
        <span className="row">
          <input autoFocus placeholder="Texte recherché" value={query} onFocus={(e) => e.target.select()} onChange={(e) => setQuery(e.target.value)} />
          {FLAGS.map(([k, label, Icon]) => (
            <button key={k} className="icon" title={label} aria-pressed={options[k]} onClick={() => setOptions({ ...options, [k]: !options[k] })}>
              <Icon size={15} />
            </button>
          ))}
        </span>
        <input placeholder="Fichiers, par exemple *.rs" value={options.glob ?? ""} onChange={(e) => setOptions({ ...options, glob: e.target.value || null })} />
      </div>
      <div className="scroll">
        {error && <p className="empty error-text">{error}</p>}
        {result && !error && (
          <p className="search-count">
            {result.matches.length}{result.truncated ? "+" : ""} résultat{result.matches.length > 1 ? "s" : ""} dans {groups.size} fichier{groups.size > 1 ? "s" : ""}
          </p>
        )}
        {[...groups].map(([path, matches]) => (
          <details key={path} open>
            <summary title={path}>{baseName(path)} <small>{dirName(path)}</small> <b className="badge">{matches.length}</b></summary>
            {matches.map((m) => {
              // La colonne est exprimée en unités UTF-16, comme les indices JavaScript.
              const i = m.column - 1;
              const from = Math.max(0, i - 30);
              return (
                <button key={`${m.line}:${m.column}`} className="match" onClick={() => void openFile(path, m)}>
                  <span className="line-no">{m.line}</span>
                  <span className="ellipsis">
                    {from > 0 ? "…" : ""}{m.text.slice(from, i).trimStart()}<mark>{m.text.slice(i, i + m.length)}</mark>{m.text.slice(i + m.length)}
                  </span>
                </button>
              );
            })}
          </details>
        ))}
      </div>
    </div>
  );
}
