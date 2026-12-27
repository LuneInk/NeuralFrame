// Both overlay entry points translate synchronously, outside React. Prepare
// the dictionary before the first preferences message can populate their caches.
import english from "./locales/en.json" with { type: "json" };
import { installCatalog } from "./i18n";

installCatalog(english);
export { setLanguage, t } from "./i18n";
