import { useEffect, useRef } from "react";
import { languageOf, monaco } from "../../services/monaco";
import { useApp } from "../../stores/app";

export function DiffView({ before, after, path }: { before: string; after: string; path: string }) {
  const host = useRef<HTMLDivElement>(null);
  const fontSize = useApp((s) => s.settings?.font_size ?? 13);
  useEffect(() => {
    const lang = languageOf(path);
    const original = monaco.editor.createModel(before, lang);
    const modified = monaco.editor.createModel(after, lang);
    const ed = monaco.editor.createDiffEditor(host.current!, {
      readOnly: true, originalEditable: false, automaticLayout: true, minimap: { enabled: false }, fontSize,
      scrollBeyondLastLine: false, renderSideBySide: true, useInlineViewWhenSpaceIsLimited: true,
      renderSideBySideInlineBreakpoint: 760, hideUnchangedRegions: { enabled: true }, renderOverviewRuler: false,
      fontFamily: "'Cascadia Code', Consolas, monospace",
    });
    ed.setModel({ original, modified });
    const once = ed.onDidUpdateDiff(() => {
      once.dispose();
      ed.revealFirstDiff();
    });
    return () => {
      ed.dispose();
      original.dispose();
      modified.dispose();
    };
  }, [before, after, path, fontSize]);
  return <div className="editor-layer" ref={host} />;
}
