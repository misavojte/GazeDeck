// Runs in the page before the app. Stands in for Tauri's injected IPC: the
// same globals `@tauri-apps/api/mocks` sets, with commands answered by the
// Node-side `MockBackend` and events delivered from it via __uiReviewEmit.
(() => {
  const callbacks = new Map();
  const listeners = new Map(); // event -> [handler id]
  let next = 1;

  function transformCallback(cb, once = false) {
    const id = next++;
    callbacks.set(id, (data) => {
      if (once) callbacks.delete(id);
      return cb && cb(data);
    });
    return id;
  }

  async function invoke(cmd, args = {}) {
    switch (cmd) {
      case "plugin:event|listen": {
        const list = listeners.get(args.event) ?? [];
        list.push(args.handler);
        listeners.set(args.event, list);
        return args.handler;
      }
      case "plugin:event|unlisten": {
        const list = listeners.get(args.event) ?? [];
        listeners.set(args.event, list.filter((h) => h !== args.eventId && h !== args.id));
        return null;
      }
      case "plugin:event|emit":
        window.__uiReviewEmit(args.event, args.payload);
        return null;
    }
    const r = await window.__uiReviewInvoke(cmd, args);
    if (r.ok) return r.value;
    throw r.error;
  }

  window.__uiReviewEmit = (event, payload) => {
    for (const id of listeners.get(event) ?? []) {
      const cb = callbacks.get(id);
      if (cb) cb({ event, id, payload });
    }
  };

  window.__TAURI_INTERNALS__ = {
    invoke,
    transformCallback,
    unregisterCallback: (id) => callbacks.delete(id),
    runCallback: (id, data) => callbacks.get(id)?.(data),
    callbacks,
    metadata: { currentWindow: { label: "main" }, currentWebview: { windowLabel: "main", label: "main" } },
  };
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener: () => {} };
})();
