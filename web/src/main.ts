import { mount } from "svelte";
import App from "./App.svelte";
import "./app.css";

const target = document.getElementById("app");
if (!target) throw new Error("no #app element");
mount(App, { target });
// Started after all, later than index.html waits for: its notice is wrong now.
document.getElementById("not-started")?.remove();

// The service worker keeps nothing, so every open loads this page from the
// server; it stays registered so it replaces the earlier workers that kept
// the app in a cache. Vite's dev server has none.
if ("serviceWorker" in navigator && import.meta.env.PROD) {
  void navigator.serviceWorker.register("/sw.js");
}
