import { render } from "solid-js/web";

import { App } from "./App";
import { connect } from "./store";
import "@vscode/codicons/dist/codicon.css";
import "./style.css";

// Dropped or clicked content must never replace the app.
for (const kind of ["dragover", "drop"]) addEventListener(kind, (event) => event.preventDefault());
addEventListener("contextmenu", (event) => {
  const target = event.target as HTMLElement;
  const useful = target.closest("textarea, input") || getSelection()?.toString();
  if (!useful) event.preventDefault();
});

const app = document.getElementById("app");
if (app) render(() => <App />, app);
connect();
