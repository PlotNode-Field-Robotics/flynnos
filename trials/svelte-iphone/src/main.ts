import { mount } from "svelte";
import "./app.css";
import App from "./App.svelte";
import { markFirstScreen, startDiag } from "./lib/diag.svelte";

startDiag();
const target = document.getElementById("app");
if (!target) throw new Error("missing #app");
mount(App, { target });
markFirstScreen();
