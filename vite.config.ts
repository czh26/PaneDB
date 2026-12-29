import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";

const host = process.env.TAURI_DEV_HOST;

export default defineConfig({
  plugins: [react(), tailwindcss()],
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    host: host || false,
    hmr: host
      ? {
          protocol: "ws",
          host,
          port: 1421,
        }
      : undefined,
    watch: {
      ignored: ["**/src-tauri/**", "**/crates/**"],
    },
  },
  build: {
    target: "esnext",
    rollupOptions: {
      output: {
        manualChunks(id) {
          if (!id.includes("node_modules")) return undefined;
          if (
            id.includes("@codemirror") ||
            id.includes("@lezer") ||
            id.includes("style-mod") ||
            id.includes("w3c-keyname") ||
            id.includes("crelt")
          ) {
            return "vendor-codemirror";
          }
          if (id.includes("dockview")) {
            return "vendor-dockview";
          }
          if (
            id.includes("lucide-react") ||
            id.includes("i18next") ||
            id.includes("@tanstack")
          ) {
            return "vendor-ui";
          }
          if (id.includes("@tauri-apps")) {
            return "vendor-tauri";
          }
          if (
            id.includes("/react/") ||
            id.includes("\\react\\") ||
            id.includes("react-dom") ||
            id.includes("scheduler") ||
            id.includes("zustand")
          ) {
            return "vendor-react";
          }
          return "vendor-misc";
        },
      },
    },
  },
});
