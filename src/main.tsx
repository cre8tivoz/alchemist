import { createRoot } from "react-dom/client";
import App from "./App";
import { initSpellPersistence } from "./state/spell-persistence";
import "./styles/globals.css";

// Load spells once and save every change, from any screen.
initSpellPersistence();

createRoot(document.getElementById("root")!).render(<App />);
