// Chemins relatifs au projet, toujours séparés par « / ».

export const baseName = (p: string) => p.slice(p.lastIndexOf("/") + 1);
export const dirName = (p: string) => (p.includes("/") ? p.slice(0, p.lastIndexOf("/")) : "");
export const join = (dir: string, name: string) => (dir ? `${dir}/${name}` : name);
/** `p` est `dir` ou se trouve dedans. */
export const isWithin = (p: string, dir: string) => p === dir || p.startsWith(`${dir}/`);
/** Déplace `p` quand `from` est renommé en `to`. */
export const rebase = (p: string, from: string, to: string) => (isWithin(p, from) ? to + p.slice(from.length) : p);

/** Interprète la saisie de la barre d'adresse : adresse, hôte local ou recherche. */
export function toUrl(input: string): string {
  const s = input.trim();
  if (/^https?:\/\//i.test(s)) return s;
  if (/^(localhost|127\.0\.0\.1|\[::1\])(:\d+)?(\/|$)/i.test(s)) return `http://${s}`;
  if (!/\s/.test(s) && /^[^/?#]+\.[a-z]{2,}(:\d+)?([/?#]|$)/i.test(s)) return `https://${s}`;
  return `https://duckduckgo.com/?q=${encodeURIComponent(s)}`;
}
