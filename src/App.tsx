import { useEffect } from "react";
import { Group, Panel, Separator, useDefaultLayout } from "react-resizable-panels";
import { Chat } from "./components/Chat/Chat";
import { DialogHost } from "./components/common/DialogHost";
import { Toasts } from "./components/common/Toasts";
import { EditorPane } from "./components/Editor/EditorPane";
import { QuickOpen } from "./components/Explorer/QuickOpen";
import { RightPanel } from "./components/RightPanel";
import { SettingsModal } from "./components/Settings/SettingsModal";
import { NewSession } from "./components/Sidebar/NewSession";
import { Sidebar } from "./components/Sidebar/Sidebar";
import { Welcome } from "./components/Sidebar/Welcome";
import { useAppEvents } from "./hooks/useAppEvents";
import { useApp } from "./stores/app";
import { useEditor } from "./stores/editor";

export default function App() {
  const { ready, session, modal, dialog, init } = useApp();
  const hasTabs = useEditor((s) => s.tabs.length > 0);
  useAppEvents();
  useEffect(() => void init(), [init]);

  const outer = useDefaultLayout({ id: "main", storage: localStorage, panelIds: ["sidebar", "center", "right"] });
  const inner = useDefaultLayout({
    id: "center", storage: localStorage, panelIds: hasTabs ? ["editor", "chat"] : ["chat"],
  });
  if (!ready) return null;

  return (
    <>
      <Group className="app" orientation="horizontal" defaultLayout={outer.defaultLayout} onLayoutChanged={outer.onLayoutChanged}>
        <Panel id="sidebar" defaultSize={230} minSize={170} maxSize={420} groupResizeBehavior="preserve-pixel-size">
          <Sidebar />
        </Panel>
        <Separator className="sep" />
        {session ? (
          <>
            <Panel id="center" minSize={380}>
              <Group orientation="horizontal" defaultLayout={inner.defaultLayout} onLayoutChanged={inner.onLayoutChanged}>
                {hasTabs && (
                  <>
                    <Panel id="editor" defaultSize="58%" minSize={220}>
                      <EditorPane />
                    </Panel>
                    <Separator className="sep" />
                  </>
                )}
                <Panel id="chat" minSize={260}>
                  <Chat />
                </Panel>
              </Group>
            </Panel>
            <Separator className="sep" />
            <Panel id="right" defaultSize={380} minSize={240} groupResizeBehavior="preserve-pixel-size">
              <RightPanel key={session.id} />
            </Panel>
          </>
        ) : (
          <Panel id="center">
            <Welcome />
          </Panel>
        )}
      </Group>
      {modal === "settings" && <SettingsModal />}
      {modal === "new-session" && <NewSession />}
      {modal === "quick-open" && session && <QuickOpen />}
      {dialog && <DialogHost key={dialog.title} {...dialog} />}
      <Toasts />
    </>
  );
}
