import { useCallback, useEffect, useRef, useState } from "react";
import { api, errText, isPreview, isTauri } from "./api";
import type { BenchEvent, Dashboard as DashboardData } from "./types";
import { TopBar } from "./components/TopBar";
import { Dashboard } from "./components/Dashboard";
import { ConfigureSlot } from "./components/ConfigureSlot";
import { SettingsModal } from "./components/SettingsModal";
import { Workspace } from "./components/workspace/Workspace";
import { Toast, useDebouncedCallback } from "./components/common";
import { BRAND } from "./theme/brand";

export default function App() {
  const [data, setData] = useState<DashboardData | null>(null);
  const [view, setView] = useState<string | null>(null);
  const [configure, setConfigure] = useState<number | null>(null);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [toast, setToast] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const subs = useRef(new Set<(e: BenchEvent) => void>());

  const loadDashboard = useCallback(async () => {
    try {
      setData(await api.dashboard());
    } catch (e) {
      setError(errText(e));
    }
  }, []);
  const refresh = useDebouncedCallback(loadDashboard, 200);

  useEffect(() => {
    if (!isTauri && !isPreview) return;
    loadDashboard();
    let unlisten: (() => void) | null = null;
    api.listen((e) => {
      subs.current.forEach((cb) => cb(e));
      if (e.kind !== "chat_stream") refresh();
    }).then((u) => (unlisten = u));
    // First run: guide model selection.
    api.settings().then((s) => {
      if (!s.model) setSettingsOpen(true);
    }).catch(() => {});
    const t = setInterval(loadDashboard, 15000);
    return () => {
      unlisten?.();
      clearInterval(t);
    };
  }, [loadDashboard]);

  const subscribe = useCallback((cb: (e: BenchEvent) => void) => {
    subs.current.add(cb);
    return () => {
      subs.current.delete(cb);
    };
  }, []);
  const onError = useCallback((s: string) => setError(s), []);
  const onToast = useCallback((s: string) => setToast(s), []);

  if (!isTauri && !isPreview) {
    return (
      <div className="not-in-app">
        <h1 className="pixel">{BRAND.name}</h1>
        <p>This is the {BRAND.name} desktop app's interface. Open it from the app icon, or run <code>npm run app:dev</code>.</p>
        <p className="muted">Developers: add <code>?preview</code> to the URL for a labeled preview with sample data (no agents run).</p>
      </div>
    );
  }

  return (
    <div className="app">
      {isPreview && <div className="preview-banner">Development preview: sample data only. No models or agents are running.</div>}
      <TopBar data={data} onSettings={() => setSettingsOpen(true)} onHome={() => setView(null)} onError={onError} />
      <main>
        {view ? (
          <Workspace key={view} projectId={view} onBack={() => { setView(null); loadDashboard(); }} onError={onError} onToast={onToast} subscribe={subscribe} />
        ) : data ? (
          <Dashboard data={data} onOpen={setView} onSetup={setConfigure} />
        ) : (
          <div className="loading">Loading…</div>
        )}
      </main>
      {configure !== null && (
        <ConfigureSlot
          slot={configure}
          onClose={() => setConfigure(null)}
          onDone={(id, warning) => {
            setConfigure(null);
            if (warning) setToast(warning);
            loadDashboard();
            setView(id);
          }}
        />
      )}
      {settingsOpen && <SettingsModal onClose={() => { setSettingsOpen(false); loadDashboard(); }} />}
      {toast && <Toast text={toast} onDone={() => setToast(null)} />}
      {error && (
        <div className="error-toast" role="alert">
          <span>{error}</span>
          <button className="icon-btn" onClick={() => setError(null)} aria-label="Dismiss">×</button>
        </div>
      )}
    </div>
  );
}
