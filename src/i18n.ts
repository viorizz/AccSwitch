// UI strings live in ./locales/*.json, shared with the backend (src-tauri/src/i18n.rs).
// To add a language: copy en.json, translate it, and register it here and there.
import en from "./locales/en.json";
import fr from "./locales/fr.json";
import de from "./locales/de.json";

export type Key = keyof typeof en;
export const LOCALES: Record<string, Record<Key, string>> = { en, fr, de };

let lang = "en";
export const getLang = (): string => lang;

/// The OS language if we have it, else English.
export function detectLang(): string {
  const l = navigator.language.slice(0, 2).toLowerCase();
  return l in LOCALES ? l : "en";
}

/// Select a language and translate every `data-i18n` / `data-i18n-title` element.
export function setLang(l: string) {
  lang = l in LOCALES ? l : "en";
  document.documentElement.lang = lang;
  document.querySelectorAll<HTMLElement>("[data-i18n]").forEach((el) => { el.textContent = t(el.dataset.i18n as Key); });
  document.querySelectorAll<HTMLElement>("[data-i18n-title]").forEach((el) => { el.title = t(el.dataset.i18nTitle as Key); });
}

export function t(key: Key, vars: Record<string, unknown> = {}): string {
  return LOCALES[lang][key].replace(/\{(\w+)\}/g, (m, k) => (k in vars ? String(vars[k]) : m));
}
