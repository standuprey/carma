import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import "./index.css";

const favicon = document.createElement("link");
favicon.rel = "icon";
favicon.href =
  "data:image/svg+xml," +
  encodeURIComponent(
    '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 512 512"><rect width="512" height="512" rx="112" fill="#1E2B3A"/><path d="M317.62 363.6 A124 124 0 1 1 317.62 148.4" fill="none" stroke="#F3EFE6" stroke-width="44" stroke-linecap="round"/><circle cx="256" cy="256" r="40" fill="#9FBFA9"/></svg>',
  );
document.head.appendChild(favicon);

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
