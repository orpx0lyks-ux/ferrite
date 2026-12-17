// Processus ferrite-agent : une ligne JSON par message sur stdin/stdout.

import { ChildProcessWithoutNullStreams, spawn } from "node:child_process";
import { existsSync } from "node:fs";
import * as path from "node:path";
import * as vscode from "vscode";
import type { AgentEvent } from "./types";

type Pending = { resolve: (v: unknown) => void; reject: (e: Error) => void };

export class AgentProcess implements vscode.Disposable {
  private proc: ChildProcessWithoutNullStreams | null = null;
  private pending = new Map<number, Pending>();
  private next = 1;
  private ready: Promise<void> | null = null;
  private readonly events = new vscode.EventEmitter<{ session: string; event: AgentEvent }>();
  private readonly exits = new vscode.EventEmitter<string>();
  /** Événements de l'agent, par session. */
  readonly onEvent = this.events.event;
  /** Le processus s'est arrêté ; le message explique pourquoi. */
  readonly onExit = this.exits.event;

  constructor(
    private readonly extensionPath: string,
    private readonly workspace: string,
    private readonly log: vscode.OutputChannel,
  ) {}

  /** Programme à lancer : réglage, puis celui fourni avec l'extension, puis celui de Ferrite installé. */
  executable(): string {
    const configured = vscode.workspace.getConfiguration("ferrite").get<string>("agentPath")?.trim();
    if (configured) return configured;
    const candidates = [
      path.join(this.extensionPath, "bin", "ferrite-agent.exe"),
      path.join(process.env.LOCALAPPDATA ?? "", "Ferrite", "ferrite-agent.exe"),
    ];
    return candidates.find((c) => existsSync(c)) ?? candidates[0];
  }

  start(): Promise<void> {
    if (this.ready) return this.ready;
    this.ready = new Promise<void>((resolve, reject) => {
      const exe = this.executable();
      if (!existsSync(exe)) {
        reject(new Error(`ferrite-agent.exe introuvable : ${exe}. Le réglage « ferrite.agentPath » permet d'en indiquer un.`));
        return;
      }
      this.log.appendLine(`Démarrage : ${exe} --workspace "${this.workspace}"`);
      const proc = spawn(exe, ["--workspace", this.workspace], { windowsHide: true, stdio: ["pipe", "pipe", "pipe"] });
      this.proc = proc;
      let buf = "";
      let started = false;
      proc.stdout.setEncoding("utf8");
      proc.stdout.on("data", (chunk: string) => {
        buf += chunk;
        let i: number;
        while ((i = buf.indexOf("\n")) >= 0) {
          const line = buf.slice(0, i).trim();
          buf = buf.slice(i + 1);
          if (!line) continue;
          let msg: any;
          try {
            msg = JSON.parse(line);
          } catch {
            this.log.appendLine(`Ligne illisible : ${line.slice(0, 200)}`);
            continue;
          }
          if (typeof msg.id === "number") {
            const p = this.pending.get(msg.id);
            this.pending.delete(msg.id);
            if (!p) continue;
            if (msg.error !== undefined) p.reject(new Error(String(msg.error)));
            else p.resolve(msg.result);
          } else if (msg.event === "ready") {
            started = true;
            resolve();
          } else if (msg.event === "fatal") {
            this.log.appendLine(`Erreur : ${msg.message}`);
            reject(new Error(msg.message));
          } else if (msg.event === "agent") {
            this.events.fire({ session: msg.session_id, event: msg.data });
          }
        }
      });
      proc.stderr.setEncoding("utf8");
      proc.stderr.on("data", (d: string) => this.log.append(d));
      proc.on("error", (e) => {
        this.log.appendLine(`Lancement impossible : ${e.message}`);
        reject(e);
      });
      proc.on("exit", (code) => {
        this.log.appendLine(`ferrite-agent arrêté (code ${code})`);
        const why = new Error("L'agent s'est arrêté");
        for (const p of this.pending.values()) p.reject(why);
        this.pending.clear();
        this.proc = null;
        this.ready = null;
        if (!started) reject(new Error(`ferrite-agent s'est arrêté au démarrage (code ${code}). Voir « Ferrite : Afficher le journal ».`));
        else this.exits.fire(`L'agent s'est arrêté (code ${code}).`);
      });
    });
    this.ready.catch(() => (this.ready = null));
    return this.ready;
  }

  async call<T = unknown>(method: string, params: Record<string, unknown> = {}): Promise<T> {
    await this.start();
    const proc = this.proc;
    if (!proc) throw new Error("L'agent n'est pas démarré");
    const id = this.next++;
    return new Promise<T>((resolve, reject) => {
      this.pending.set(id, { resolve: resolve as (v: unknown) => void, reject });
      proc.stdin.write(JSON.stringify({ id, method, params }) + "\n");
    });
  }

  /** Ferme l'entrée : l'agent arrête ses sessions puis se termine ; forcé après 5 s. */
  stop(): void {
    const proc = this.proc;
    if (!proc) return;
    proc.stdin.end();
    const timer = setTimeout(() => {
      if (proc.exitCode === null && proc.pid) spawn("taskkill", ["/T", "/F", "/PID", String(proc.pid)], { windowsHide: true });
    }, 5000);
    proc.once("exit", () => clearTimeout(timer));
  }

  dispose(): void {
    this.stop();
    this.events.dispose();
    this.exits.dispose();
  }
}
