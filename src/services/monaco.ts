// Configuration de Monaco : workers locaux, thème, langages, navigation vers les définitions.

import * as monaco from "monaco-editor";
import EditorWorker from "monaco-editor/editor/editor.worker.js?worker";
import CssWorker from "monaco-editor/language/css/css.worker.js?worker";
import HtmlWorker from "monaco-editor/language/html/html.worker.js?worker";
import JsonWorker from "monaco-editor/language/json/json.worker.js?worker";
import TsWorker from "monaco-editor/language/typescript/ts.worker.js?worker";
import type { SearchMatch } from "../types";
import { api } from "./ipc";

self.MonacoEnvironment = {
  getWorker(_, label) {
    if (label === "json") return new JsonWorker();
    if (label === "css" || label === "scss" || label === "less") return new CssWorker();
    if (label === "html" || label === "handlebars" || label === "razor") return new HtmlWorker();
    if (label === "typescript" || label === "javascript") return new TsWorker();
    return new EditorWorker();
  },
};

monaco.editor.defineTheme("ferrite", {
  base: "vs-dark",
  inherit: true,
  rules: [
    { token: "comment", foreground: "7a7f87", fontStyle: "italic" },
    { token: "keyword", foreground: "e0975f" },
    { token: "string", foreground: "a5c38a" },
    { token: "number", foreground: "d6b47c" },
    { token: "type", foreground: "8fbcd4" },
  ],
  colors: {
    "editor.background": "#1b1c1f",
    "editor.lineHighlightBackground": "#222327",
    "editorLineNumber.foreground": "#565a62",
    "editorLineNumber.activeForeground": "#a9adb5",
    "editorGutter.background": "#1b1c1f",
    "editor.selectionBackground": "#4a3a2d",
    "editorWidget.background": "#25262a",
    "editorWidget.border": "#36383d",
    "editorCursor.foreground": "#e0975f",
    "diffEditor.insertedTextBackground": "#4f7a4633",
    "diffEditor.removedTextBackground": "#9a4a4433",
    "diffEditor.insertedLineBackground": "#4f7a4626",
    "diffEditor.removedLineBackground": "#9a4a4426",
    "scrollbarSlider.background": "#4a4d5460",
    focusBorder: "#00000000",
  },
});
monaco.editor.setTheme("ferrite");

// TOML n'est pas fourni par Monaco.
monaco.languages.register({ id: "toml", extensions: [".toml"], filenames: ["Cargo.lock"] });
monaco.languages.setLanguageConfiguration("toml", {
  comments: { lineComment: "#" },
  brackets: [["[", "]"], ["{", "}"]],
  autoClosingPairs: [{ open: "[", close: "]" }, { open: "{", close: "}" }, { open: '"', close: '"' }],
});
monaco.languages.setMonarchTokensProvider("toml", {
  tokenizer: {
    root: [
      [/#.*$/, "comment"],
      [/^\s*\[\[?[^\]]*\]\]?/, "type"],
      [/[\w.-]+(?=\s*=)/, "keyword"],
      [/"""/, "string", "@multi"],
      [/"([^"\\]|\\.)*"/, "string"],
      [/'[^']*'/, "string"],
      [/\d{4}-\d{2}-\d{2}[T\d:.Z+-]*/, "number"],
      [/[+-]?\d[\d_.eExXa-fA-F]*/, "number"],
      [/\b(true|false)\b/, "keyword"],
    ],
    multi: [[/"""/, "string", "@pop"], [/[^"]+|"/, "string"]],
  },
});

// Sans les types de node_modules, le service TypeScript signalerait à tort tous les imports.
for (const d of [monaco.typescript.typescriptDefaults, monaco.typescript.javascriptDefaults]) {
  d.setDiagnosticsOptions({ noSemanticValidation: true, noSuggestionDiagnostics: true });
  d.setCompilerOptions({ jsx: monaco.typescript.JsxEmit.Preserve, allowJs: true, target: 99 });
  // Définitions et références viennent de l'index Rust, qui couvre tout le projet.
  d.setModeConfiguration({ ...d.modeConfiguration, definitions: false, references: false });
}

export function languageOf(path: string): string {
  const name = path.slice(path.lastIndexOf("/") + 1).toLowerCase();
  const ext = name.includes(".") ? name.slice(name.lastIndexOf(".")) : "";
  for (const l of monaco.languages.getLanguages()) {
    if (l.filenames?.some((f) => f.toLowerCase() === name) || (ext && l.extensions?.includes(ext))) return l.id;
  }
  return "plaintext";
}

const SCHEME = "ferrite";
export const uriOf = (session: string, path: string) =>
  monaco.Uri.from({ scheme: SCHEME, authority: session, path: `/${path}` });

/** Branché par l'éditeur : ouvre un fichier à une position. */
export interface EditorHost {
  sessionId: () => string | null;
  open: (path: string, at?: { line: number; column: number }) => Promise<void>;
}

const INDEXED = ["rust", "cpp", "c", "csharp", "python", "javascript", "typescript"];

export function installNavigation(host: EditorHost) {
  const locate = async (
    model: monaco.editor.ITextModel, pos: monaco.Position, find: (s: string, word: string) => Promise<SearchMatch[]>,
  ) => {
    const word = model.getWordAtPosition(pos);
    const session = host.sessionId();
    if (!word || !session || model.uri.scheme !== SCHEME) return [];
    const found = await find(session, word.word);
    // L'aperçu de Monaco exige un modèle pour chaque fichier cité.
    const files = [...new Set(found.map((f) => f.path))].slice(0, 30);
    await Promise.all(
      files.map(async (p) => {
        const uri = uriOf(session, p);
        if (monaco.editor.getModel(uri)) return;
        const f = await api.read(session, p).catch(() => null);
        if (f && !monaco.editor.getModel(uri)) monaco.editor.createModel(f.content, languageOf(p), uri);
      }),
    );
    return found
      .filter((f) => files.includes(f.path))
      .map((f) => ({
        uri: uriOf(session, f.path),
        range: new monaco.Range(f.line, f.column, f.line, f.column + f.length),
      }));
  };
  monaco.languages.registerDefinitionProvider(INDEXED, {
    provideDefinition: (m, p) =>
      locate(m, p, (s, w) => api.definitions(s, m.uri.path.slice(1), w)),
  });
  monaco.languages.registerReferenceProvider(INDEXED, {
    provideReferences: (m, p) => locate(m, p, (s, w) => api.references(s, w)),
  });
  monaco.editor.registerEditorOpener({
    openCodeEditor: (_, uri, at) => {
      if (uri.scheme !== SCHEME) return false;
      const pos = at && ("startLineNumber" in at ? { line: at.startLineNumber, column: at.startColumn } : { line: at.lineNumber, column: at.column });
      void host.open(uri.path.slice(1), pos);
      return true;
    },
  });
}

export { monaco };
