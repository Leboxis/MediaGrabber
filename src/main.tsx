import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { ThemeProvider } from "next-themes";

import "@fontsource/archivo/latin-400.css";
import "@fontsource/archivo/latin-500.css";
import "@fontsource/archivo/latin-600.css";
import "@fontsource/archivo/latin-700.css";
import "@fontsource/archivo/latin-ext-400.css";
import "@fontsource/archivo/latin-ext-500.css";
import "@fontsource/archivo/latin-ext-600.css";
import "@fontsource/archivo/latin-ext-700.css";
import "@fontsource/ibm-plex-mono/latin-400.css";
import "@fontsource/ibm-plex-mono/latin-500.css";
import "@fontsource/ibm-plex-mono/latin-600.css";
import "@fontsource/ibm-plex-mono/latin-ext-400.css";
import "@fontsource/ibm-plex-mono/latin-ext-500.css";
import "@fontsource/ibm-plex-mono/latin-ext-600.css";

import App from "./App";
import "./styles/shadcn.css";
import "./styles/app.css";

const container = document.getElementById("root");

if (!container) {
  throw new Error("Élément #root introuvable");
}

createRoot(container).render(
  <StrictMode>
    <ThemeProvider
      attribute="data-theme"
      defaultTheme="dark"
      enableSystem={false}
      storageKey="mg-theme"
    >
      <App />
    </ThemeProvider>
  </StrictMode>,
);
