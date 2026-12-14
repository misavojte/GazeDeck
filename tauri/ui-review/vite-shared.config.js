// The app's Vite config for a dev server that outlives Playwright runs
// (mutation-test runs).
// HMR still runs on every file change, so a changed module and the Tailwind
// CSS that scans it are invalidated and logged (`hmr update`, `page reload`);
// nothing reaches a page: an update landing mid-test would remount the app
// under the test. Each page loads what is served when it asks.
import { mergeConfig } from "vite";
import base from "../vite.config.js";

/** @returns {import("vite").Plugin} */
function muteHmr() {
  return {
    name: "ui-review:mute-hmr",
    configureServer(server) {
      // Client channel only: the SSR environment's channel carries Vite's own module requests.
      const mute = () => {};
      server.ws.send = mute;
      server.environments.client.hot.send = mute;
    },
  };
}

export default async (/** @type {import("vite").ConfigEnv} */ env) =>
  mergeConfig(typeof base === "function" ? await base(env) : base, {
    // Own dep cache: the config differs from a run's own server, which may run beside it.
    cacheDir: "node_modules/.vite-shared",
    plugins: [muteHmr()],
  });
