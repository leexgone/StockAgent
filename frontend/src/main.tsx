import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { BrowserRouter } from "react-router-dom";
import App from "./App";
import "./styles/tokens.css";
import "./styles/ui.css";
import "./styles/dashboard.css";
import "./styles/chat.css";
import "./styles/holdings.css";
import "./styles/analysis.css";
import "./styles/diagnosis.css";
import "./styles/wechat.css";

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <BrowserRouter>
      <App />
    </BrowserRouter>
  </StrictMode>,
);
