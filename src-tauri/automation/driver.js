// Bench native UI test driver. Injected into the real app's webview ONLY when
// the BENCH_UI_SCRIPT environment variable names a scenario file. It drives the
// real DOM (fills inputs, clicks buttons) so actions travel the real Tauri IPC
// path. These are DOM events, not OS-level mouse/keyboard events.
(function () {
  if (window.__bt) return;
  const inv = (cmd, args) => window.__TAURI_INTERNALS__.invoke(cmd, args);
  const log = (line) => inv("ui_test_report", { line: String(line) }).catch(() => {});
  window.addEventListener("error", (e) => log("FRONTEND_ERROR " + (e.message || e.error)));
  window.addEventListener("unhandledrejection", (e) => log("FRONTEND_REJECTION " + (e.reason && (e.reason.message || e.reason))));
  const origErr = console.error;
  console.error = function (...a) { log("CONSOLE_ERROR " + a.map(String).join(" ").slice(0, 500)); origErr.apply(console, a); };
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  async function waitFor(fn, timeout = 15000, label = "condition") {
    const end = Date.now() + timeout;
    while (Date.now() < end) {
      try { const v = fn(); if (v) return v; } catch (_) {}
      await sleep(100);
    }
    throw new Error("timeout waiting for " + label);
  }
  const q = (sel) => document.querySelector(sel);
  const qa = (sel) => Array.from(document.querySelectorAll(sel));
  const byText = (text, sel = "button, [role=tab], a, div, span") => qa(sel).find((el) => el.textContent.trim() === text || el.textContent.includes(text));
  function fill(el, text) {
    const proto = el.tagName === "TEXTAREA" ? HTMLTextAreaElement.prototype : el.tagName === "SELECT" ? HTMLSelectElement.prototype : HTMLInputElement.prototype;
    Object.getOwnPropertyDescriptor(proto, "value").set.call(el, text);
    el.dispatchEvent(new Event(el.tagName === "SELECT" ? "change" : "input", { bubbles: true }));
  }
  function click(el) {
    if (!el) throw new Error("click: element not found");
    el.dispatchEvent(new MouseEvent("mousedown", { bubbles: true }));
    el.dispatchEvent(new MouseEvent("mouseup", { bubbles: true }));
    el.click();
  }
  async function run(name, fn) {
    log("SCENARIO_START " + name);
    try { await fn(); log("SCENARIO_PASS " + name); }
    catch (e) { log("SCENARIO_FAIL " + name + " :: " + (e && e.message ? e.message : e)); }
  }
  window.__bt = { inv, log, sleep, waitFor, q, qa, byText, fill, click, run, done: () => log("DONE") };
})();
