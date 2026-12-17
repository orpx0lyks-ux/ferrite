import { useEffect, useRef } from "react";
import { monaco } from "../../services/monaco";
import { saveUiState, useApp } from "../../stores/app";
import { docs, useEditor } from "../../stores/editor";

/** Un seul éditeur, dont on change le modèle à chaque onglet. */
export function CodeEditor() {
  const host = useRef<HTMLDivElement>(null);
  const editor = useRef<monaco.editor.IStandaloneCodeEditor>(null);
  const shown = useRef<string | null>(null);
  const tab = useEditor((s) => s.tabs.find((t) => t.id === s.active));
  const reveal = useEditor((s) => s.reveal);
  const fontSize = useApp((s) => s.settings?.font_size ?? 13);
  const path = tab?.kind === "file" ? tab.path : null;

  useEffect(() => {
    const ed = monaco.editor.create(host.current!, {
      model: null, automaticLayout: true, fontFamily: "'Cascadia Code', Consolas, monospace", minimap: { enabled: false },
      smoothScrolling: true, scrollBeyondLastLine: false, bracketPairColorization: { enabled: true },
      stickyScroll: { enabled: true }, renderWhitespace: "selection", padding: { top: 6 }, fixedOverflowWidgets: true,
    });
    editor.current = ed;
    ed.onDidChangeCursorPosition(() => saveUiState());
    return () => {
      const doc = shown.current && docs.get(shown.current);
      if (doc) doc.view = ed.saveViewState();
      shown.current = null;
      editor.current = null;
      ed.dispose();
    };
  }, []);

  useEffect(() => editor.current?.updateOptions({ fontSize }), [fontSize]);

  useEffect(() => {
    const ed = editor.current;
    if (!ed) return;
    const prev = shown.current && docs.get(shown.current);
    if (prev && ed.getModel() === prev.model) prev.view = ed.saveViewState();
    shown.current = path;
    const doc = path ? docs.get(path) : undefined;
    ed.setModel(doc?.model ?? null);
    if (doc) {
      if (doc.view) ed.restoreViewState(doc.view);
      ed.focus();
    }
  }, [path]);

  useEffect(() => {
    const ed = editor.current;
    if (!ed || !reveal || reveal.id !== path) return;
    const range = new monaco.Range(reveal.line, reveal.column, reveal.line, reveal.column + reveal.length);
    ed.setSelection(range);
    ed.revealRangeInCenter(range);
    ed.focus();
  }, [reveal, path]);

  return <div className="editor-layer" ref={host} style={{ visibility: path ? "visible" : "hidden" }} />;
}
