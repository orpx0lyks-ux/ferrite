import { Square, Terminal } from "lucide-react";
import { useEffect } from "react";
import { api, errorOf } from "../../services/ipc";
import { useAgent } from "../../stores/agent";
import { useApp } from "../../stores/app";

/** Programmes lancés par l'agent : toujours visibles, et arrêtables d'un clic. */
export function ProcessesBar() {
  const { sessionId, processes } = useAgent();
  const running = processes.some((p) => p.running);

  // Un programme peut s'arrêter seul : on relit la liste tant qu'il en tourne.
  useEffect(() => {
    if (!sessionId || !running) return;
    const t = setInterval(() => {
      void api.processes(sessionId).then((list) => {
        if (useAgent.getState().sessionId === sessionId) useAgent.setState({ processes: list });
      });
    }, 3000);
    return () => clearInterval(t);
  }, [sessionId, running]);

  if (!sessionId || !processes.length) return null;
  const stop = async (name: string) => {
    try {
      useAgent.setState({ processes: await api.processStop(sessionId, name) });
    } catch (e) {
      useApp.getState().toast(errorOf(e).message, "error");
    }
  };
  return (
    <div className="processes" aria-label="Programmes lancés par l'agent">
      {processes.map((p) => (
        <span key={p.name} className={`process ${p.running ? "on" : "off"}`} title={`${p.command}\nPID ${p.pid}`}>
          <Terminal size={12} />
          <b>{p.name}</b>
          <span className="state">{p.running ? (p.inspect_port ? "en cours, pilotable" : "en cours") : `arrêté (${p.exit_code ?? "?"})`}</span>
          <button className="icon" title={p.running ? `Arrêter ${p.name}` : "Retirer"} onClick={() => void stop(p.name)}>
            <Square size={11} />
          </button>
        </span>
      ))}
    </div>
  );
}
