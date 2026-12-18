/** Glisser un fichier ou un dossier du projet (explorateur, onglets) vers la zone de saisie du chat. */
import type React from "react";

export const PATH_DRAG = "application/x-ferrite-path";
export const TAB_DRAG = "application/x-ferrite-tab";

export function startPathDrag(e: React.DragEvent, path: string, isDir: boolean) {
  e.dataTransfer.setData(PATH_DRAG, JSON.stringify({ path, isDir }));
  e.dataTransfer.setData("text/plain", path);
  e.dataTransfer.effectAllowed = "copyMove";
}

/** Référence insérée dans le message : chemin relatif au projet, « / » final pour un dossier. */
export function mention(path: string, isDir: boolean) {
  const p = path.replace(/\\/g, "/").replace(/\/+$/, "");
  return "`" + (p ? (isDir ? `${p}/` : p) : "./") + "`";
}

/** Insère `text` à la position du curseur, en le séparant du texte voisin par des espaces. */
export function insertAt(value: string, start: number, end: number, text: string) {
  const before = value.slice(0, start);
  const after = value.slice(end);
  const left = before && !/\s$/.test(before) ? " " : "";
  const right = after && !/^\s/.test(after) ? " " : after ? "" : " ";
  const inserted = left + text + right;
  return { value: before + inserted + after, caret: before.length + inserted.length };
}
