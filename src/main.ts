import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { getVersion } from "@tauri-apps/api/app";
import { listen } from "@tauri-apps/api/event";
import { check as checkForUpdate } from "@tauri-apps/plugin-updater";
import { relaunch } from "@tauri-apps/plugin-process";
import { detectLang, getLang, LOCALES, setLang, t, type Key } from "./i18n";

// Eager-load every icon as a URL, keyed by basename (e.g. "HomeStateOn").
const ICONS: Record<string, string> = import.meta.glob("./assets/icons/*.svg", {
  eager: true,
  query: "?url",
  import: "default",
}) as Record<string, string>;
const iconByName: Record<string, string> = {};
for (const [path, url] of Object.entries(ICONS)) {
  iconByName[path.split("/").pop()!.replace(/\.svg$/, "")] = url;
}
const icon = (name: string): string => iconByName[name] ?? "";

interface Acct {
  id: string;
  name: string;
  sub: string;
  current: boolean;
}
interface Keybinds {
  show_hide: string;
  hide_window: string;
  quick_switch: string;
}
interface RemoteControl {
  enabled: boolean;
  port: number;
}
interface Settings {
  language: string; // "" until first launch picks one
  relaunch_after_switch: boolean;
  reopen_minimised: boolean;
  warn_if_game_running: boolean;
  keybinds: Keybinds;
  remote_control: RemoteControl;
}
interface Meta {
  labels: Record<string, string>;
  pins: Record<string, string[]>;
  first_run_done: boolean;
}
interface ReleaseInfo {
  latest_version: string;
  notes: string;
  pub_date: string;
  current_version: string;
  update_available: boolean;
  fetched: boolean;
}
interface RemoteStatus {
  enabled: boolean;
  running: boolean;
  port: number;
}
type Action = "refresh" | "add";
interface Platform {
  key: string;
  name: string;
  letter: string;
  cls: string;
  color: string;
  iconBase: string;
  installed: string;
  running: string;
  list: string;
  switchCmd: string;
  removeCmd: string;
  actions: Action[];
  addMode: "capture" | "signout";
  saveCurrent?: string;
  addNew?: string;
  map: (a: any) => Acct;
}

const $ = <T extends HTMLElement = HTMLElement>(id: string): T => document.getElementById(id) as T;

const DEFAULT_SETTINGS: Settings = {
  language: "",
  relaunch_after_switch: true,
  reopen_minimised: false,
  warn_if_game_running: true,
  keybinds: { show_hide: "Ctrl+Space", hide_window: "Escape", quick_switch: "1" },
  remote_control: { enabled: false, port: 0 },
};

let settings: Settings = { ...DEFAULT_SETTINGS };
let meta: Meta = { labels: {}, pins: {}, first_run_done: false };
let busy = false;
let recordingActive = false;
let numbered: { p: Platform; a: Acct }[] = [];
const lastAccts: Map<string, Acct[]> = new Map();
/// Platforms in "remove accounts" mode, with the ids ticked so far.
const selecting: Map<string, Set<string>> = new Map();
const runningMap: Map<string, boolean> = new Map();

// ---------- Off/On icon swapping ----------
// Off = idle / not hovered; On = hovered OR active (toggled / running / selected).
const statefuls: Array<{ img: HTMLImageElement; on: string; active: () => boolean }> = [];
function bindStateful(img: HTMLImageElement, off: string, on: string, active: () => boolean) {
  statefuls.push({ img, on, active });
  img.dataset.off = off;
  // Listen on the parent (the icon has pointer-events:none), so hovering the
  // button itself flips the icon — not just hovering the icon pixels.
  const host = img.parentElement ?? img;
  const render = () => { img.src = icon(img.dataset.hover === "1" || active() ? on : off); };
  host.addEventListener("mouseenter", () => { img.dataset.hover = "1"; render(); });
  host.addEventListener("mouseleave", () => { img.dataset.hover = "0"; render(); });
  render();
}
function refreshStateful() {
  for (const e of statefuls) {
    e.img.src = icon(e.img.dataset.hover === "1" || e.active() ? e.on : e.img.dataset.off ?? "");
  }
}

function relTime(ts: string): string {
  const n = Number(ts);
  if (!n) return "";
  const diff = Date.now() / 1000 - n;
  if (diff < 60) return t("time.just_now");
  const rel = (secs: number, unit: Intl.RelativeTimeFormatUnit) =>
    new Intl.RelativeTimeFormat(getLang()).format(-Math.floor(diff / secs), unit);
  if (diff < 3600) return rel(60, "minute");
  if (diff < 86400) return rel(3600, "hour");
  if (diff < 2592000) return rel(86400, "day");
  return rel(2592000, "month");
}

function initials(name: string): string {
  const parts = name.replace(/[_.\-]+/g, " ").trim().split(/\s+/).filter(Boolean);
  if (!parts.length) return "?";
  if (parts.length === 1) return parts[0].slice(0, 2).toUpperCase();
  return (parts[0][0] + parts[1][0]).toUpperCase();
}

function escapeHtml(s: string): string {
  return s.replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[c] as string));
}

function setStatus(text: string, kind: "" | "busy" | "error" = "") {
  const el = $("status");
  el.textContent = text;
  el.className = "status" + (kind ? " " + kind : "");
}

// ---------- keybind parsing / matching ----------
// Keybinds are stored normalized as "Mod+…+Key", e.g. "Ctrl+Space", "Escape".
const MOD_ALIASES: Record<string, string> = {
  control: "ctrl", ctrl: "ctrl",
  alt: "alt", opt: "alt", option: "alt",
  shift: "shift",
  super: "super", meta: "super", win: "super", cmd: "super", command: "super",
};
const KEY_ALIASES: Record<string, string> = {
  " ": "space", space: "space",
  escape: "escape", esc: "escape",
  enter: "enter", return: "enter",
  tab: "tab", backspace: "backspace",
};
function canonMods(arr: string[]): Set<string> {
  return new Set(arr.map((m) => MOD_ALIASES[m.toLowerCase()] ?? m.toLowerCase()));
}
function canonKey(k: string): string {
  return KEY_ALIASES[k.toLowerCase()] ?? k.toLowerCase();
}
function eventMods(e: KeyboardEvent): Set<string> {
  const s = new Set<string>();
  if (e.ctrlKey) s.add("ctrl");
  if (e.altKey) s.add("alt");
  if (e.shiftKey) s.add("shift");
  if (e.metaKey) s.add("super");
  return s;
}
function isBareModifier(e: KeyboardEvent): boolean {
  return !!MOD_ALIASES[e.key.toLowerCase()];
}
/// Does this keydown match the given combo? Requires exact modifier set.
function eventMatchesCombo(e: KeyboardEvent, combo: string): boolean {
  const parts = combo.split("+").map((s) => s.trim()).filter(Boolean);
  const keyTok = parts.pop() ?? "";
  const wantMods = canonMods(parts);
  if (canonKey(e.key) !== canonKey(keyTok)) return false;
  const em = eventMods(e);
  return em.size === wantMods.size && [...wantMods].every((m) => em.has(m));
}
/// Turn a keydown into a normalized combo string, or null for a bare modifier.
function recordCombo(e: KeyboardEvent): string | null {
  if (isBareModifier(e)) return null;
  const mods: string[] = [];
  if (e.ctrlKey) mods.push("Ctrl");
  if (e.altKey) mods.push("Alt");
  if (e.shiftKey) mods.push("Shift");
  if (e.metaKey) mods.push("Super");
  let key = e.key === " " ? "Space" : e.key;
  return [...mods, key].join("+");
}
/// Human-friendly display, e.g. "Ctrl + Space", "Esc".
function prettyCombo(combo: string): string {
  if (!combo) return "—";
  return combo
    .split("+")
    .map((p) => p.trim())
    .filter(Boolean)
    .map((p) => {
      switch (p.toLowerCase()) {
        case "ctrl": case "alt": case "shift": case "super":
        case "space": case "escape": case "enter": case "tab":
          return t(`key.${p.toLowerCase()}` as Key);
        case "backspace": return "⌫";
        default: return p.length === 1 ? p.toUpperCase() : p;
      }
    })
    .join(" + ");
}
/// Display label for the quick-switch starting digit, e.g. "1 – 9".
function quickSwitchLabel(base: string): string {
  const b = parseInt(base, 10);
  if (isNaN(b)) return "1 – 9";
  return b >= 9 ? "9" : `${b} – 9`;
}

function labelKey(p: Platform, a: Acct): string {
  return `${p.key}:${a.id}`;
}
function dispName(p: Platform, a: Acct): string {
  return meta.labels[labelKey(p, a)] || a.name;
}

// Discord ships disabled in releases (see README, “Why no Discord?”): its
// undocumented LevelDB internals plus passwordless browser login made the
// support risk outweigh the value. Flip to true to bring it back — the
// backend command surface stays in place either way.
const ENABLE_DISCORD = false;

const PLATFORMS: Platform[] = [
  {
    key: "steam", name: "Steam", letter: "S", cls: "steam", color: "#58a7de", iconBase: "Steam",
    installed: "steam_installed", running: "steam_running",
    list: "steam_list_accounts", switchCmd: "steam_switch", removeCmd: "steam_remove",
    actions: ["refresh", "add"], addMode: "signout", addNew: "steam_sign_out",
    map: (a) => ({
      id: a.steam_id64,
      name: a.persona_name || a.account_name || a.steam_id64,
      sub: a.account_name || relTime(a.timestamp) || "Steam",
      current: !!a.current,
    }),
  },
  {
    key: "epic", name: "Epic Games", letter: "E", cls: "epic", color: "#dcdce2", iconBase: "EpicGames",
    installed: "epic_installed", running: "epic_running",
    list: "epic_list_accounts", switchCmd: "epic_switch", removeCmd: "epic_remove",
    actions: ["add"], addMode: "capture", saveCurrent: "epic_save_current", addNew: "epic_add_new",
    map: (a) => ({ id: a.id, name: a.name || a.id, sub: a.account_name || "Epic Games", current: !!a.current }),
  },
  ...(ENABLE_DISCORD
    ? [{
        key: "discord", name: "Discord", letter: "D", cls: "discord", color: "#5865f2", iconBase: "Discord",
        installed: "discord_installed", running: "discord_running",
        list: "discord_list_accounts", switchCmd: "discord_switch", removeCmd: "discord_remove",
        actions: ["add"], addMode: "capture", saveCurrent: "discord_save_current", addNew: "discord_add_new",
        map: (a: any) => ({ id: a.id, name: a.name || a.id, sub: a.account_name || "Discord", current: !!a.current }),
      } as Platform]
    : []),
];

const navActive = (view: string) => !!document.querySelector(`.nav-mark[data-view="${view}"]`)?.classList.contains("active");

// ---------- titlebar / window controls ----------

function wireTitlebar() {
  bindStateful($("ic-home"), "HomeStateOff", "HomeStateOn", () => navActive("home"));
  bindStateful($("ic-manage"), "ManageStateOff", "ManageStateOn", () => navActive("manage"));
  bindStateful($("ic-settings"), "SettingsStateOff", "SettingsStateOn", () => navActive("settings"));

  const pin = $("win-pin");
  bindStateful($("ic-pin"), "AlwaysOnTopStateOff", "AlwaysOnTopStateOn", () => pin.classList.contains("active"));
  bindStateful($("ic-min"), "MinimizeStateOff", "MinimizeStateOn", () => false);
  bindStateful($("ic-close"), "CloseStateOff", "CloseStateOn", () => false);

  pin.addEventListener("click", async () => {
    const on = pin.classList.toggle("active");
    refreshStateful();
    try { await getCurrentWindow().setAlwaysOnTop(on); }
    catch { pin.classList.toggle("active", !on); refreshStateful(); }
  });
  $("win-min").addEventListener("click", () => getCurrentWindow().minimize());
  $("win-close").addEventListener("click", () => getCurrentWindow().hide());

  document.querySelectorAll(".nav-mark").forEach((el) =>
    el.addEventListener("click", () => showView((el as HTMLElement).dataset.view as "home" | "manage" | "settings"))
  );
  $("modal-close").addEventListener("click", closeAddModal);
}

// ---------- views ----------

function showView(name: "home" | "manage" | "settings") {
  document.querySelectorAll(".view").forEach((el) => el.classList.remove("active"));
  $(`view-${name}`).classList.add("active");
  document.querySelectorAll(".nav-mark").forEach((el) => el.classList.toggle("active", (el as HTMLElement).dataset.view === name));
  $("title-text").textContent = name === "home" ? "AccSwitch" : t(name === "manage" ? "manage.title" : "nav.settings");
  refreshStateful();
  if (name === "manage") renderManage();
  if (name === "settings") renderSettings();
}

// ---------- home sections ----------

function buildSections() {
  const host = $("sections");
  host.innerHTML = "";
  for (const p of PLATFORMS) {
    const sec = document.createElement("div");
    sec.className = `section ${p.cls}`;
    sec.id = `sec-${p.key}`;
    sec.innerHTML = `
      <div class="section-head">
        <img class="service-mark" id="mark-${p.key}" alt="${p.name}" />
        <div class="name">${p.name}</div>
        <div class="who" id="who-${p.key}">—</div>
        <div class="state"><span id="state-${p.key}">${t("home.checking")}</span><span class="dot" id="dot-${p.key}"></span></div>
      </div>
      <div class="chips" id="chips-${p.key}"></div>`;
    host.appendChild(sec);
    bindStateful(
      $(`mark-${p.key}`),
      `${p.iconBase}AccSwitchOff`,
      `${p.iconBase}AccSwitchOn`,
      () => runningMap.get(p.key) ?? false
    );
  }
}

async function loadPlatform(p: Platform): Promise<Acct[]> {
  const installed: boolean = await invoke(p.installed);
  const running: boolean = await invoke(p.running);
  runningMap.set(p.key, running);
  $(`state-${p.key}`).textContent = t(installed ? (running ? "home.running" : "home.closed") : "home.not_installed");
  $(`dot-${p.key}`).className = "dot" + (running ? " on" : "");

  if (!installed) return [];
  let accts: Acct[] = [];
  try {
    const raw = await invoke<any[]>(p.list);
    accts = raw.map(p.map);
  } catch (e) {
    setStatus(t("home.read_failed", { platform: p.name, error: e }), "error");
  }
  return accts;
}

function actionButton(label: string, iconName: string, title: string, onClick: () => void): HTMLButtonElement {
  const btn = document.createElement("button");
  btn.className = "section-add";
  btn.title = title;
  if (iconName) {
    const img = document.createElement("img");
    img.className = "ico";
    img.src = icon(iconName);
    btn.appendChild(img);
  }
  btn.append(label);
  btn.addEventListener("click", onClick);
  return btn;
}

function actionButtons(p: Platform, accts: Acct[]): HTMLButtonElement[] {
  const picked = selecting.get(p.key);
  if (picked) {
    const del = actionButton(t("home.remove_selected", { count: picked.size }), "TrashIcon", "", () => void removeSelected(p));
    del.classList.add("danger");
    del.disabled = !picked.size;
    const cancel = actionButton(t("common.cancel"), "", "", () => { selecting.delete(p.key); renderHome(); });
    return [del, cancel];
  }
  const out = p.actions.map((a) => a === "refresh"
    ? actionButton(t("home.refresh"), "RefreshIcon", t("home.refresh_hint"), () => { setStatus(t("home.refreshing", { platform: p.name }), "busy"); void refreshAll(); })
    : actionButton(t("home.add"), "PlusIcon", t("home.add_hint"), () => openAddModal(p)));
  if (accts.some((a) => !a.current)) {
    out.push(actionButton(t("home.remove"), "TrashIcon", t("home.remove_hint"), () => { selecting.set(p.key, new Set()); renderHome(); }));
  }
  return out;
}

// ---------- pinning ----------

function pinIndex(p: Platform, a: Acct): number {
  return (meta.pins[p.key] ?? []).indexOf(a.id);
}

/// Accounts in display order: pinned first (in pin order), then the rest.
function ordered(p: Platform): Acct[] {
  const rank = (a: Acct) => { const i = pinIndex(p, a); return i < 0 ? Infinity : i; };
  return [...(lastAccts.get(p.key) ?? [])].sort((a, b) => (rank(a) === rank(b) ? 0 : rank(a) - rank(b)));
}

async function togglePin(p: Platform, a: Acct) {
  // Rebuilt from accounts that still exist, so removed ones never hold a slot.
  const pinned = ordered(p).filter((x) => pinIndex(p, x) >= 0).map((x) => x.id);
  const ids = pinned.includes(a.id) ? pinned.filter((id) => id !== a.id) : [...pinned, a.id];
  try {
    meta = await invoke<Meta>("set_pins", { platform: p.key, ids });
    setStatus("");
    renderHome();
  } catch (e) {
    setStatus(String(e), "error");
  }
}

function renderChips(p: Platform, accts: Acct[]) {
  const who = $(`who-${p.key}`);
  const chipsHost = $(`chips-${p.key}`);
  const cur = accts.find((a) => a.current);
  if (cur) who.innerHTML = t("home.signed_in_as", { name: `<b>${escapeHtml(dispName(p, cur))}</b>` });
  else if (accts.length) who.textContent = t("home.no_session");
  else who.textContent = t("home.no_accounts");

  chipsHost.innerHTML = "";
  if (!accts.length) {
    const empty = document.createElement("div");
    empty.className = "empty";
    empty.textContent = t("home.empty", { platform: p.name });
    chipsHost.appendChild(empty);
    chipsHost.append(...actionButtons(p, accts));
    return;
  }

  const picked = selecting.get(p.key);
  chipsHost.classList.toggle("selecting", !!picked);
  accts.forEach((a) => {
    // A label in selection mode, so the whole chip toggles its checkbox.
    const chip = document.createElement(picked ? "label" : "div");
    chip.dataset.id = a.id;
    chip.className = "chip" + (a.current ? " current" : "");
    chip.title = t(a.current ? "home.active_session" : "home.click_to_switch");

    const ava = document.createElement("div");
    ava.className = "ava";
    ava.textContent = initials(dispName(p, a));

    const metaEl = document.createElement("div");
    metaEl.className = "meta";
    const top = document.createElement("div");
    top.className = "top";
    top.textContent = dispName(p, a);
    const bot = document.createElement("div");
    bot.className = "bot";
    bot.textContent = a.current ? t("home.active_now") : a.sub;
    metaEl.append(top, bot);

    if (picked) {
      const box = document.createElement("input");
      box.type = "checkbox";
      box.disabled = a.current;
      box.checked = picked.has(a.id);
      box.addEventListener("change", () => {
        if (box.checked) picked.add(a.id); else picked.delete(a.id);
        const del = chipsHost.querySelector<HTMLButtonElement>(".section-add.danger")!;
        del.disabled = !picked.size;
        del.lastChild!.textContent = t("home.remove_selected", { count: picked.size });
      });
      chip.title = a.current ? t("home.remove_current") : "";
      ava.replaceChildren(box); // same footprint as the avatar: nothing moves
    }
    chip.append(ava, metaEl);

    const pinned = pinIndex(p, a) >= 0;
    const pin = document.createElement("button");
    pin.className = "pin" + (pinned ? " on" : "");
    pin.title = t(pinned ? "home.unpin" : "home.pin");
    pin.setAttribute("aria-label", pin.title);
    pin.setAttribute("aria-pressed", String(pinned));
    const pinIcon = document.createElement("img");
    pinIcon.className = "ico";
    pinIcon.src = icon(pinned ? "PinStateOn" : "PinStateOff");
    pin.appendChild(pinIcon);
    pin.addEventListener("click", (e) => { e.stopPropagation(); void togglePin(p, a); });
    chip.appendChild(pin);

    if (!a.current && !picked) chip.addEventListener("click", () => void switchTo(p, a));
    chipsHost.appendChild(chip);
  });
  chipsHost.append(...actionButtons(p, accts));
}

/// Render every platform's chips from the last loaded accounts.
function renderHome() {
  numbered = PLATFORMS.flatMap((p) => ordered(p).filter((a) => !a.current).map((a) => ({ p, a })));
  // Pinned accounts get the first quick-switch digits.
  numbered.sort((x, y) => Number(pinIndex(y.p, y.a) >= 0) - Number(pinIndex(x.p, x.a) >= 0));
  numbered = numbered.slice(0, 9);
  for (const p of PLATFORMS) renderChips(p, ordered(p));
  numbered.forEach(({ p, a }, i) => {
    const chip = ([...$(`chips-${p.key}`).children] as HTMLElement[]).find((c) => c.dataset.id === a.id);
    const key = document.createElement("span");
    key.className = "key";
    key.textContent = String(i + 1);
    chip?.appendChild(key);
  });
}

async function refreshAll() {
  const results = await Promise.all(
    PLATFORMS.map(async (p) => ({ p, accts: await loadPlatform(p).catch(() => [] as Acct[]) }))
  );
  refreshStateful();
  for (const { p, accts } of results) {
    lastAccts.set(p.key, accts);
    const picked = selecting.get(p.key);
    if (!picked) continue;
    for (const id of picked) if (!accts.some((a) => a.id === id && !a.current)) picked.delete(id);
    if (!accts.some((a) => !a.current)) selecting.delete(p.key);
  }
  renderHome();
  if ($("view-manage").classList.contains("active")) renderManage();
  // Clear "Loading…"/"Refreshing…", but keep a result or error readable.
  if ($("status").classList.contains("busy")) setStatus("");
}

// ---------- switch ----------

function showOverlay(p: Platform, from: Acct | undefined, to: Acct) {
  const ov = $("overlay");
  ov.style.setProperty("--acc", p.color);
  ($("ov-from") as HTMLElement).textContent = from ? initials(dispName(p, from)) : "--";
  ($("ov-to") as HTMLElement).textContent = initials(dispName(p, to));
  $("ov-label").textContent = t("switch.title", { platform: p.name });
  $("ov-steps").textContent = t("switch.preparing");
  ($("ov-fill") as HTMLElement).style.width = "20%";
  ov.classList.add("show");
}

async function switchTo(p: Platform, target: Acct) {
  if (busy || target.current) return;
  busy = true;
  const from = (lastAccts.get(p.key) || []).find((a) => a.current);
  showOverlay(p, from, target);
  try {
    await step(t("switch.closing", { platform: p.name }), 40);
    const relaunch = settings.relaunch_after_switch;
    const payload: any = p.key === "steam" ? { steamId64: target.id, relaunch } : { uid: target.id, relaunch };
    await invoke(p.switchCmd, payload);
    await step(t("switch.relaunching"), 90);
    await new Promise((r) => setTimeout(r, 500));
    $("overlay").classList.remove("show");
    setStatus(t("switch.done", { name: dispName(p, target) }));
    await refreshAll();
  } catch (e) {
    $("overlay").classList.remove("show");
    setStatus(t("switch.failed", { error: e }), "error");
  } finally {
    busy = false;
  }
}

async function step(text: string, pct: number) {
  $("ov-steps").textContent = text;
  ($("ov-fill") as HTMLElement).style.width = pct + "%";
}

async function removeSelected(p: Platform) {
  const picked = selecting.get(p.key);
  const accts = ordered(p).filter((a) => picked?.has(a.id));
  if (busy || !accts.length) return;
  const names = accts.map((a) => dispName(p, a));
  const one = accts.length === 1;
  const ok = await confirmDialog(
    one ? t("remove.title_one", { name: names[0] }) : t("remove.title_many", { count: accts.length }),
    t("remove.text", { platform: p.name }),
    t("remove.action"),
    one ? [] : names,
  );
  if (!ok) return;
  busy = true;
  try {
    for (const a of accts) await invoke(p.removeCmd, p.key === "steam" ? { steamId64: a.id } : { uid: a.id });
    setStatus(one ? t("remove.done", { name: names[0] }) : t("remove.done_many", { count: accts.length }));
  } catch (e) {
    setStatus(t("remove.failed", { error: e }), "error");
  } finally {
    busy = false;
  }
  selecting.delete(p.key);
  await refreshAll();
}

// ---------- confirm dialog ----------

let onModalClose: (() => void) | null = null;

/// In-app replacement for `confirm()`. Closing it any other way means "no".
function confirmDialog(title: string, text: string, action: string, items: string[] = []): Promise<boolean> {
  return new Promise((resolve) => {
    $("modal-title").textContent = title;
    const p = document.createElement("p");
    p.className = "confirm-text";
    p.textContent = text;
    const list = document.createElement("ul");
    list.className = "confirm-list";
    for (const i of items) {
      const li = document.createElement("li");
      li.textContent = i;
      list.appendChild(li);
    }
    const row = document.createElement("div");
    row.className = "modal-row confirm-row";
    const no = document.createElement("button");
    no.className = "btn";
    no.textContent = t("common.cancel");
    no.addEventListener("click", closeAddModal);
    const yes = document.createElement("button");
    yes.className = "btn danger";
    yes.textContent = action;
    yes.addEventListener("click", () => { resolve(true); closeAddModal(); });
    row.append(no, yes);
    $("modal-body").replaceChildren(...(items.length ? [list] : []), p, row);
    onModalClose = () => resolve(false); // no-op once resolved
    $("modal").classList.add("show");
    no.focus();
  });
}

// ---------- add modal: capture (Epic) or signout (Steam) ----------

function openAddModal(p: Platform) {
  if (!p.addNew) return;
  const modal = $("modal");
  modal.style.setProperty("--acc", p.color);
  $("modal-title").textContent = t("add.title", { platform: p.name });
  const body = $("modal-body");

  if (p.addMode === "signout") {
    body.innerHTML = `
      <div class="step" id="add-step1">
        <div class="num">1</div>
        <div style="flex:1">
          <h4>${t("add.sign_out_open", { platform: p.name })}</h4>
          <p>${t("add.signout_text", { platform: p.name })}</p>
          <div class="modal-row" style="margin-top:8px"><button class="btn primary" id="add-open">${t("add.sign_out_open", { platform: p.name })}</button></div>
        </div>
      </div>
      <div class="step dim" id="add-step2">
        <div class="num">2</div>
        <div style="flex:1">
          <h4>${t("add.refresh_title")}</h4>
          <p>${t("add.refresh_text", { platform: p.name })}</p>
          <div class="modal-row" style="margin-top:8px"><button class="btn primary" id="add-refresh">${t("add.refresh_button")}</button></div>
        </div>
      </div>`;
  } else {
    body.innerHTML = `
      <div class="step" id="add-step1">
        <div class="num">1</div>
        <div style="flex:1">
          <h4>${t("add.sign_out_open", { platform: p.name })}</h4>
          <p>${t("add.capture_text", { platform: p.name })}</p>
          <div class="modal-row" style="margin-top:8px"><button class="btn primary" id="add-open">${t("add.sign_out_open", { platform: p.name })}</button></div>
        </div>
      </div>
      <div class="step dim" id="add-step2">
        <div class="num">2</div>
        <div style="flex:1">
          <h4>${t("add.name_title")}</h4>
          <p>${t("add.name_text")}</p>
          <div class="modal-row" style="margin-top:8px">
            <input id="add-name" placeholder="${t("add.name_placeholder")}" />
            <button class="btn primary" id="add-save">${t("add.save")}</button>
          </div>
        </div>
      </div>`;
  }
  modal.classList.add("show");

  const step1 = $("add-step1"), step2 = $("add-step2");
  $("add-open").addEventListener("click", async () => {
    try {
      setStatus(t("add.opening", { platform: p.name }), "busy");
      await invoke(p.addNew!, { relaunch: true });
      step1.classList.add("dim");
      step2.classList.remove("dim");
      const focusEl = $("add-name") as HTMLInputElement | null;
      if (focusEl) focusEl.focus();
      setStatus(t(p.addMode === "capture" ? "add.next_capture" : "add.next_refresh", { platform: p.name }));
    } catch (e) {
      setStatus(t("add.open_failed", { platform: p.name, error: e }), "error");
    }
  });

  if (p.addMode === "capture") {
    $("add-save").addEventListener("click", async () => {
      const name = ($("add-name") as HTMLInputElement).value.trim();
      try {
        setStatus(t("add.saving", { platform: p.name }), "busy");
        await invoke(p.saveCurrent!, { name });
        closeAddModal();
        setStatus(t("add.saved", { name: name || p.name }));
        await refreshAll();
      } catch (e) {
        setStatus(t("add.save_failed", { error: e }), "error");
      }
    });
  } else {
    $("add-refresh").addEventListener("click", async () => {
      closeAddModal();
      setStatus(t("home.refreshing", { platform: p.name }), "busy");
      await refreshAll();
    });
  }
}

function closeAddModal() {
  $("modal").classList.remove("show");
  onModalClose?.();
  onModalClose = null;
}

// ---------- manage (rename) ----------

function renderManage() {
  const host = $("manage-list");
  host.innerHTML = "";
  for (const p of PLATFORMS) {
    const accts = lastAccts.get(p.key) || [];
    const group = document.createElement("div");
    group.className = "mgroup";
    const head = document.createElement("div");
    head.className = "mgroup-head";
    const mark = document.createElement("img");
    mark.className = "service-mark";
    mark.src = icon(`${p.iconBase}AccSwitchOff`);
    const nm = document.createElement("div");
    nm.className = "name";
    nm.style.fontWeight = "600";
    nm.style.fontSize = "12px";
    nm.textContent = p.name;
    head.append(mark, nm);
    group.appendChild(head);

    if (!accts.length) {
      const empty = document.createElement("div");
      empty.className = "mgroup empty";
      empty.textContent = t("manage.empty", { platform: p.name });
      host.appendChild(empty);
      continue;
    }

    for (const a of accts) {
      const row = document.createElement("div");
      row.className = "mrow";
      const ava = document.createElement("div");
      ava.className = "ava";
      ava.textContent = initials(dispName(p, a));
      const input = document.createElement("input");
      input.type = "text";
      input.value = meta.labels[labelKey(p, a)] || "";
      input.placeholder = a.name;
      input.title = t("manage.override", { name: a.name });
      const idSub = document.createElement("div");
      idSub.className = "id";
      idSub.textContent = a.id.length > 16 ? a.id.slice(0, 16) + "…" : a.id;
      const tag = document.createElement("div");
      tag.className = "tag" + (a.current ? " cur" : "");
      tag.textContent = a.current ? t("manage.in_use") : p.name;

      const commit = async () => {
        const v = input.value.trim();
        try {
          meta = await invoke<Meta>("set_label", { platform: p.key, id: a.id, label: v });
          ava.textContent = initials(dispName(p, a));
          setStatus(v ? t("manage.renamed", { name: v }) : t("manage.name_reset"));
        } catch (e) {
          setStatus(t("manage.rename_failed", { error: e }), "error");
        }
      };
      input.addEventListener("keydown", (e) => { if (e.key === "Enter") input.blur(); });
      input.addEventListener("blur", commit);

      row.append(ava, input, idSub, tag);
      group.appendChild(row);
    }
    host.appendChild(group);
  }
}

// ---------- settings ----------

let settingsRun = 0;
let releaseInfo: ReleaseInfo | null = null;

/// `reuseInfo` skips the GitHub round-trip when only the display changed.
async function renderSettings(reuseInfo = false) {
  const run = ++settingsRun;
  const host = $("settings-grid");

  const language = card(t("settings.language"), "SettingsStateOff");
  const langRow = document.createElement("div");
  langRow.className = "srow";
  const langLabel = document.createElement("label");
  langLabel.className = "lbl";
  langLabel.htmlFor = "language";
  langLabel.textContent = t("settings.language_label");
  const langSelect = document.createElement("select");
  langSelect.id = "language";
  for (const [code, strings] of Object.entries(LOCALES)) {
    langSelect.add(new Option(strings["language.name"], code, false, code === getLang()));
  }
  langSelect.addEventListener("change", () => void changeLanguage(langSelect.value));
  langRow.append(langLabel, langSelect);
  language.appendChild(langRow);

  const onSwitch = card(t("settings.on_switch"), "OnSwitchIcon");
  onSwitch.appendChild(toggleRow(t("settings.relaunch"), settings.relaunch_after_switch, (v) => update({ relaunch_after_switch: v })));

  const windows = card(t("settings.windows"), "LaunchOnBootIcon");
  const bootOn: boolean = await invoke<boolean>("autostart_is_enabled").catch(() => false);
  windows.appendChild(toggleRow(t("settings.boot"), bootOn, async (v) => {
    try {
      await invoke(v ? "autostart_enable" : "autostart_disable");
      setStatus(t(v ? "settings.boot_on" : "settings.boot_off"));
    } catch (e) {
      setStatus(t("common.failed", { error: e }), "error");
    }
  }));

  const curVer = await getVersion().catch(() => "0.0.1");
  const updates = card(t("updates.title"), "UpdateIcon");
  if (!reuseInfo) releaseInfo = await invoke<ReleaseInfo>("get_release_info").catch(() => null);
  const info = releaseInfo;
  const vrow = document.createElement("div");
  vrow.className = "version-row";
  if (!info || !info.fetched) {
    vrow.innerHTML = `<span>${t("updates.current")} <b>v${curVer}</b></span><span class="dim">${t("updates.unreachable")}</span>`;
  } else if (info.update_available) {
    vrow.innerHTML = `<span>${t("updates.current")} <b>v${info.current_version}</b></span><span class="acc">${t("updates.available", { version: escapeHtml(info.latest_version) })}</span>`;
  } else {
    vrow.innerHTML = `<span>${t("updates.current")} <b>v${info.current_version}</b></span><span class="dim">${t("updates.up_to_date")}</span>`;
  }
  updates.appendChild(vrow);

  if (info && info.update_available) {
    const installBtn = document.createElement("button");
    installBtn.className = "btn primary";
    installBtn.textContent = t("updates.install");
    installBtn.addEventListener("click", () => void doUpdate());
    updates.appendChild(installBtn);
  }

  const notesCard = card(t("notes.title"), "PatchNotesIcon");
  const notesBox = document.createElement("div");
  notesBox.className = "patchnotes";
  notesBox.textContent = info && info.notes
    ? info.notes
    : t(info ? "notes.none" : "notes.unavailable");
  notesCard.appendChild(notesBox);

  const hotkeys = card(t("hotkeys.title"), "HotkeysIcon");
  hotkeys.appendChild(hotkeyEditRow(
    t("hotkeys.panel"),
    () => (settings.keybinds.show_hide ? prettyCombo(settings.keybinds.show_hide) : t("hotkeys.disabled")),
    (combo) => invoke<Keybinds>("set_keybind", { key: "show_hide", value: combo }),
    t("hotkeys.panel_hint"),
  ));
  hotkeys.appendChild(hotkeyEditRow(
    t("hotkeys.quick"),
    () => quickSwitchLabel(settings.keybinds.quick_switch),
    async (combo) => {
      if (combo.length !== 1 || !/[1-9]/.test(combo)) throw t("error.quick_digit");
      return invoke<Keybinds>("set_keybind", { key: "quick_switch", value: combo });
    },
    t("hotkeys.quick_hint"),
  ));
  hotkeys.appendChild(hotkeyEditRow(
    t("hotkeys.hide"),
    () => prettyCombo(settings.keybinds.hide_window),
    (combo) => invoke<Keybinds>("set_keybind", { key: "hide_window", value: combo }),
    t("hotkeys.hide_hint"),
  ));
  const resetBtn = document.createElement("button");
  resetBtn.className = "btn subtle";
  resetBtn.style.alignSelf = "flex-start";
  resetBtn.textContent = t("hotkeys.reset");
  resetBtn.addEventListener("click", async () => {
    try {
      settings = { ...settings, keybinds: await invoke<Keybinds>("reset_keybinds") };
      setStatus(t("hotkeys.reset_done"));
      void renderSettings();
    } catch (e) {
      setStatus(t("hotkeys.reset_failed", { error: e }), "error");
    }
  });
  hotkeys.appendChild(resetBtn);

  const data = card(t("data.title"), "StoredDataIcon");
  const text = document.createElement("div");
  text.className = "text";
  text.textContent = t("data.text");
  data.appendChild(text);
  const dataRow = document.createElement("div");
  dataRow.className = "srow";
  const openBtn = document.createElement("button");
  openBtn.className = "btn";
  openBtn.textContent = t("data.open");
  openBtn.addEventListener("click", () => void invoke("open_data_dir").catch((e) => setStatus(t("common.failed", { error: e }), "error")));
  const wipeBtn = document.createElement("button");
  wipeBtn.className = "btn";
  wipeBtn.style.borderColor = "var(--danger-border)";
  wipeBtn.style.color = "var(--danger)";
  wipeBtn.textContent = t("data.wipe");
  wipeBtn.addEventListener("click", async () => {
    if (!(await confirmDialog(t("data.wipe_title"), t("data.wipe_text"), t("data.wipe")))) return;
    try {
      await invoke("wipe_all_sessions");
      setStatus(t("data.wiped"));
      await refreshAll();
    } catch (e) {
      setStatus(t("data.wipe_failed", { error: e }), "error");
    }
  });
  dataRow.append(openBtn, wipeBtn);
  data.appendChild(dataRow);

  const streamdeck = card("Stream Deck", "HotkeysIcon");
  const remote = await invoke<RemoteStatus>("get_remote_status").catch(() => ({ enabled: false, running: false, port: 0 } as RemoteStatus));
  settings.remote_control.enabled = remote.enabled;
  streamdeck.appendChild(toggleRow(t("remote.enable"), remote.enabled, async (v) => {
    try {
      const port = settings.remote_control.port || 0;
      const st = await invoke<RemoteStatus>("set_remote_control", { enabled: v, port });
      settings.remote_control.enabled = st.enabled;
      setStatus(st.running ? t("remote.on", { port: st.port }) : t("remote.off"));
      void renderSettings();
    } catch (e) {
      setStatus(t("common.failed", { error: e }), "error");
      void renderSettings();
    }
  }));
  const remoteInfo = document.createElement("div");
  remoteInfo.className = "text";
  remoteInfo.style.lineHeight = "1.55";
  remoteInfo.textContent = remote.running
    ? t("remote.on_text", { port: remote.port })
    : t("remote.off_text");
  streamdeck.appendChild(remoteInfo);

  if (run !== settingsRun) return; // a newer render superseded this one
  host.replaceChildren(language, onSwitch, windows, updates, notesCard, hotkeys, data, streamdeck);
}

async function changeLanguage(lang: string) {
  await update({ language: lang }); // first: the backend translates from the saved value
  setLang(lang);
  $("title-text").textContent = t("nav.settings");
  await renderSettings(true);
  $("language").focus();
  await refreshAll();
}

async function doUpdate() {
  try {
    setStatus(t("updates.checking"), "busy");
    const upd = await checkForUpdate();
    if (!upd) { setStatus(t("updates.latest")); void renderSettings(); return; }
    setStatus(t("updates.downloading", { version: upd.version }), "busy");
    await upd.downloadAndInstall();
    setStatus(t("updates.restarting"));
    await relaunch();
  } catch (e) {
    setStatus(t("updates.failed", { error: e }), "error");
  }
}

function card(title: string, iconName: string): HTMLElement {
  const c = document.createElement("div");
  c.className = "scard";
  const h = document.createElement("h3");
  const img = document.createElement("img");
  img.className = "ico";
  img.src = icon(iconName);
  h.appendChild(img);
  h.append(title);
  c.appendChild(h);
  return c;
}

function toggleRow(label: string, on: boolean, onChange: (v: boolean) => void): HTMLElement {
  const row = document.createElement("div");
  row.className = "srow";
  const lbl = document.createElement("div");
  lbl.className = "lbl";
  lbl.textContent = label;
  const tg = document.createElement("div");
  tg.className = "toggle" + (on ? " on" : "");
  tg.innerHTML = `<span class="off">${t("common.off")}</span><span class="on">${t("common.on")}</span>`;
  tg.addEventListener("click", () => {
    const next = !tg.classList.contains("on");
    tg.classList.toggle("on", next);
    onChange(next);
  });
  row.append(lbl, tg);
  return row;
}

function hotkeyEditRow(
  label: string,
  currentText: () => string,
  onSave: (combo: string) => Promise<Keybinds>,
  title: string,
): HTMLElement {
  const row = document.createElement("div");
  row.className = "hotkey-row";
  const lbl = document.createElement("div");
  lbl.className = "lbl";
  lbl.style.flex = "1";
  lbl.textContent = label;
  const field = document.createElement("button");
  field.className = "field recordable";
  field.type = "button";
  field.textContent = currentText();
  field.title = title;
  field.addEventListener("click", () => startRecording(field, currentText, onSave));
  row.append(lbl, field);
  return row;
}

/// Listen for one key chord, send it to the backend, and reflect the result.
/// Escape cancels; Backspace clears (used to disable the global hotkey).
function startRecording(
  field: HTMLButtonElement,
  currentText: () => string,
  onSave: (combo: string) => Promise<Keybinds>,
) {
  if (field.dataset.recording === "1") return;
  field.dataset.recording = "1";
  field.classList.add("recording");
  const prev = field.textContent;
  field.textContent = t("hotkeys.press");
  recordingActive = true;
  field.blur();

  const finish = (cancelled: boolean) => {
    recordingActive = false;
    field.dataset.recording = "0";
    field.classList.remove("recording");
    field.textContent = cancelled ? prev : currentText();
    window.removeEventListener("keydown", onKey, true);
  };

  const onKey = (e: KeyboardEvent) => {
    e.preventDefault();
    e.stopPropagation();
    if (e.key === "Escape") { finish(true); return; }
    if (e.key === "Backspace" && !e.ctrlKey && !e.altKey && !e.metaKey && !e.shiftKey) {
      onSave("")
        .then((kb) => { settings = { ...settings, keybinds: kb }; finish(false); })
        .catch((err) => { setStatus(t("hotkeys.not_saved", { error: err }), "error"); finish(true); });
      return;
    }
    const combo = recordCombo(e);
    if (!combo) return; // a bare modifier — keep listening for the full chord
    onSave(combo)
      .then((kb) => { settings = { ...settings, keybinds: kb }; finish(false); })
      .catch((err) => { setStatus(t("hotkeys.not_saved", { error: err }), "error"); finish(true); });
  };

  window.addEventListener("keydown", onKey, true);
}

async function update(patch: Partial<Settings>) {
  settings = { ...settings, ...patch };
  try {
    await invoke("save_settings_cmd", { settings });
  } catch (e) {
    setStatus(t("settings.save_failed", { error: e }), "error");
  }
}

// ---------- first-run welcome ----------

async function maybeShowWelcome() {
  if (meta.first_run_done) return;
  const detect = $("welcome-detect");
  detect.innerHTML = "";
  for (const p of PLATFORMS) {
    const on: boolean = await invoke<boolean>(p.installed).catch(() => false);
    const tile = document.createElement("div");
    tile.className = "welcome-tile " + (on ? "on" : "off");
    tile.style.setProperty("--acc", p.color);
    tile.style.setProperty("--acc-soft", hexToSoft(p.color));
    tile.innerHTML = `
      <div class="th">
        <img class="service-mark" src="${icon(p.iconBase + "AccSwitch" + (on ? "On" : "Off"))}" alt="${p.name}" />
        ${on ? '<span class="tick">✓</span>' : ""}
      </div>
      <div><div class="tn">${p.name}</div><div class="ts">${t(on ? "welcome.detected" : "home.not_installed")}</div></div>`;
    detect.appendChild(tile);
  }
  $("welcome").classList.add("show");
}

function hexToSoft(hex: string): string {
  const m = hex.replace("#", "");
  if (m.length !== 6) return "rgba(255,255,255,.12)";
  const r = parseInt(m.slice(0, 2), 16);
  const g = parseInt(m.slice(2, 4), 16);
  const b = parseInt(m.slice(4, 6), 16);
  return `rgba(${r},${g},${b},.16)`;
}

// ---------- boot ----------

window.addEventListener("DOMContentLoaded", async () => {
  setLang(detectLang());
  wireTitlebar();
  buildSections();

  window.addEventListener("keydown", (e) => {
    // While recording a keybind, the recorder owns key handling.
    if (recordingActive) return;

    const inField =
      e.target instanceof HTMLInputElement ||
      e.target instanceof HTMLTextAreaElement ||
      (e.target as HTMLElement | null)?.isContentEditable === true;

    // Escape always closes the modal / blurs an input, regardless of binding.
    if (e.key === "Escape") {
      const modal = $("modal");
      if (modal.classList.contains("show")) { closeAddModal(); return; }
      if (e.target instanceof HTMLInputElement) { (e.target as HTMLInputElement).blur(); return; }
    }

    if ($("modal").classList.contains("show")) return;

    // Configurable hide-to-tray key (ignored while typing in a field).
    if (!inField && eventMatchesCombo(e, settings.keybinds.hide_window)) {
      e.preventDefault();
      void getCurrentWindow().hide();
      return;
    }

    // Configurable quick-switch digit row.
    if (!inField && !selecting.size) {
      const base = parseInt(settings.keybinds.quick_switch, 10);
      if (!isNaN(base) && !e.ctrlKey && !e.altKey && !e.metaKey && e.key >= String(base) && e.key <= "9") {
        const idx = Number(e.key) - base;
        const item = numbered[idx];
        if (item) { e.preventDefault(); void switchTo(item.p, item.a); }
      }
    }
  });

  $("welcome-continue").addEventListener("click", async () => {
    $("welcome").classList.remove("show");
    try { await invoke("complete_first_run"); } catch { /* ignore */ }
  });

  try {
    settings = { ...DEFAULT_SETTINGS, ...(await invoke<Settings>("get_settings")) };
    if (!settings.language) await update({ language: detectLang() });
  } catch { /* defaults */ }
  setLang(settings.language || detectLang());
  try { meta = await invoke<Meta>("get_meta"); } catch { /* defaults */ }

  // A switch triggered externally (Stream Deck plugin) bumps the webview to refresh.
  void listen("remote-refresh", () => { void refreshAll(); });

  setStatus(t("home.loading"), "busy");
  await refreshAll();
  await maybeShowWelcome();
});
