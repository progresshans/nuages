// Optional UI helpers. Generated clients and browser sessions stay usable
// in a plain JavaScript or TypeScript application without React.
import { useEffect, useReducer, useRef, useState } from "react";
import { SessionChanged } from "./wire.js";

// Pass a stable loader (e.g. useCallback) for a read. Never retry writes
// in an effect. A later page cannot display the previous page's response.
export function useRequest(load) {
  const [revision, reload] = useReducer(n => n + 1, 0);
  const [result, setResult] = useState(null);
  useEffect(() => {
    let active = true;
    Promise.resolve().then(load).then(
      data => { if (active) setResult({ load, revision, data }); },
      error => { if (active) setResult({ load, revision, error }); },
    );
    return () => { active = false; };
  }, [load, revision]);
  const current = result?.load === load && result.revision === revision ? result : null;
  return { data: current?.data, error: current?.error, loading: !current, reload };
}

// Broadcast only that a session changed. On return from a non-React tab,
// check the current cookie after any active account change has settled.
export function useSessionWatch(api, name, active, reset, report) {
  const channel = useRef(null);
  const callbacks = useRef({ reset, report });
  useEffect(() => { callbacks.current = { reset, report }; }, [reset, report]);
  useEffect(() => {
    if (!api) return;
    let disposed = false;
    function changed() {
      if (disposed) return;
      api.invalidate();
      active.current = null;
      callbacks.current.reset(new SessionChanged());
    }
    const bus = typeof BroadcastChannel === "function" ? new BroadcastChannel(`nuages.${name}.session`) : null;
    channel.current = bus;
    if (bus) bus.onmessage = changed;
    async function visible() {
      if (disposed || document.visibilityState !== "visible") return;
      if (active.current) {
        active.current.onReturn = visible;
        return;
      }
      try {
        await api.checkSession();
      } catch (error) {
        if (disposed) return;
        if (error instanceof SessionChanged || error.status === 401) changed();
        else if (!active.current) callbacks.current.report(error);
      }
    }
    document.addEventListener("visibilitychange", visible);
    return () => {
      disposed = true;
      document.removeEventListener("visibilitychange", visible);
      bus?.close();
      channel.current = null;
    };
  }, [api, name, active]);
  return () => channel.current?.postMessage("changed");
}
