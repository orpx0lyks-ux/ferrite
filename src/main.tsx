import { createRoot } from "react-dom/client";
import App from "./App";
import "@xterm/xterm/css/xterm.css";
import "./styles/global.css";

createRoot(document.getElementById("root")!).render(<App />);
