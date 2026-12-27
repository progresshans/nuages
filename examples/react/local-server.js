// The browser sends a session cookie through this proxy. Keep the forwarded
// surface explicit. The Nuages server validates the original Host and Origin.
export function localServer(env = process.env) {
  const target = new URL(env.NUAGES_BACKEND ?? "http://127.0.0.1:8000");
  if (!["http:", "https:"].includes(target.protocol) ||
      !["127.0.0.1", "localhost", "[::1]"].includes(target.hostname) ||
      target.username || target.password || target.search || target.hash ||
      target.pathname !== "/") {
    throw new Error("NUAGES_BACKEND must be a loopback HTTP(S) origin");
  }
  const value = env.NUAGES_FRONTEND_PORT ?? "5173";
  if (!/^[1-9][0-9]{0,4}$/.test(value) || Number(value) > 65535) {
    throw new Error("NUAGES_FRONTEND_PORT must be an integer from 1 to 65535");
  }
  if (Number(value) === Number(target.port || (target.protocol === "https:" ? 443 : 80))) {
    throw new Error("The frontend and Nuages need distinct listening ports");
  }
  const proxy = { target: target.origin, changeOrigin: false };
  return {
    host: "127.0.0.1", port: Number(value), strictPort: true,
    proxy: {
      "^/openapi\\.json(?:\\?|$)": { ...proxy },
      "/api/": { ...proxy },
    },
  };
}
