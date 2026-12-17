import { useState } from "react";
import type { DialogResult, DialogSpec } from "../../stores/app";
import { Modal } from "./Modal";

export function DialogHost(p: DialogSpec & { resolve: (r: DialogResult) => void }) {
  const [text, setText] = useState(p.input?.value ?? "");
  const submit = () => p.resolve({ text });
  return (
    <Modal title={p.title} onClose={() => p.resolve(null)} width={440}>
      <form
        onSubmit={(e) => {
          e.preventDefault();
          submit();
        }}
      >
        {p.body && <p className="dialog-body">{p.body}</p>}
        {p.input && (
          <input
            autoFocus value={text} placeholder={p.input.placeholder} onChange={(e) => setText(e.target.value)}
            onFocus={(e) => e.target.select()}
          />
        )}
        <div className="dialog-actions">
          <button type="button" className="btn" onClick={() => p.resolve(null)}>Annuler</button>
          {p.alt && <button type="button" className="btn" onClick={() => p.resolve("alt")}>{p.alt}</button>}
          <button className={p.danger ? "btn danger" : "btn primary"} autoFocus={!p.input} disabled={!!p.input && !text.trim()}>
            {p.confirm}
          </button>
        </div>
      </form>
    </Modal>
  );
}
