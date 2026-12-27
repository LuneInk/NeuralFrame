import "./liquid-glass.css";
import { readStorage } from "./storage";
import { createRoot } from "react-dom/client";
import App from "./App";
import { ensureLanguageReady, needsLanguageLoad, t } from "./i18n";
import { installGlassSpecular } from "./glassGlow";
import { installDisclosureMotion } from "./disclosureMotion";
import { installTooltips } from "./tooltip";
import { setWindowVisible } from "./windowVisibility";
document.documentElement.dataset.theme = readStorage("neuralframe.theme") === "dark" ? "dark" : "light";
installGlassSpecular();
installTooltips();
installDisclosureMotion();
if (window.lab) {
  window.lab.onWindowVisibility?.(setWindowVisible);
  const mount = () => {
    createRoot(document.getElementById("root")!).render(<App />);
  };
  if (needsLanguageLoad()) void ensureLanguageReady().catch(() => {}).finally(mount);
  else mount();
} else {
  const renderOutsideDesktop = () => {
    const explanation = document.createElement("main");
    explanation.style.padding = "32px";
    explanation.textContent = t("请通过 NeuralFrame 桌面程序打开。此页面需要本机游戏与组件接口。");
    document.getElementById("root")!.append(explanation);
  };
  if (needsLanguageLoad()) void ensureLanguageReady().catch(() => {}).finally(renderOutsideDesktop);
  else renderOutsideDesktop();
}
