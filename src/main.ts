import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { getVersion } from "@tauri-apps/api/app";
import { listen } from "@tauri-apps/api/event";
import { check as checkForUpdate } from "@tauri-apps/plugin-updater";
import { relaunch } from "@tauri-apps/plugin-process";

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
  relaunch_after_switch: boolean;
  reopen_minimised: boolean;
  warn_if_game_running: boolean;
  keybinds: Keybinds;
  remote_control: RemoteControl;
}
interface Meta {
  labels: Record<string, string>;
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
  relaunch_after_switch: true,
  reopen_minimised: false,
  warn_if_game_running: true,
  keybinds: { show_hide: "Ctrl+Space", hide_window: "Escape", quick_switch: "1" },
  remote_control: { enabled: false, port: 0 },
};

let settings: Settings = { ...DEFAULT_SETTINGS };
let meta: Meta = { labels: {}, first_run_done: false };
let busy = false;
let recordingActive = false;
let numbered: { p: Platform; a: Acct }[] = [];
const lastAccts: Map<string, Acct[]> = new Map();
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
  if (diff < 60) return "just now";
  if (diff < 3600) return `${Math.floor(diff / 60)} min ago`;
  if (diff < 86400) return `${Math.floor(diff / 3600)} hours ago`;
  if (diff < 604800) return `${Math.floor(diff / 86400)} days ago`;
  return `${Math.floor(diff / 2592000)} months ago`;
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
        case "ctrl": return "Ctrl";
        case "alt": return "Alt";
        case "shift": return "Shift";
        case "super": return "Win";
        case "space": return "Space";
        case "escape": return "Esc";
        case "enter": return "Enter";
        case "tab": return "Tab";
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
  $("title-text").textContent = name === "home" ? "AccSwitch" : name === "manage" ? "Accounts" : "Settings";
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
        <div class="state"><span id="state-${p.key}">checking…</span><span class="dot" id="dot-${p.key}"></span></div>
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
  $(`state-${p.key}`).textContent = installed ? (running ? "running" : "closed") : "not installed";
  $(`dot-${p.key}`).className = "dot" + (running ? " on" : "");

  if (!installed) {
    renderChips(p, []);
    return [];
  }
  let accts: Acct[] = [];
  try {
    const raw = await invoke<any[]>(p.list);
    accts = raw.map(p.map);
  } catch (e) {
    setStatus(`Could not read ${p.name} accounts: ${e}`, "error");
  }
  renderChips(p, accts);
  return accts;
}

function actionButtons(p: Platform): HTMLButtonElement[] {
  const out: HTMLButtonElement[] = [];
  for (const a of p.actions) {
    const btn = document.createElement("button");
    btn.className = "section-add";
    const img = document.createElement("img");
    img.className = "ico";
    img.src = icon(a === "refresh" ? "RefreshIcon" : "PlusIcon");
    btn.appendChild(img);
    const label = document.createElement("span");
    label.textContent = a === "refresh" ? "Refresh" : "Add account";
    btn.appendChild(label);
    if (a === "refresh") {
      btn.title = "Re-scan saved accounts.";
      btn.addEventListener("click", () => { setStatus(`Refreshing ${p.name}…`, "busy"); void refreshAll(); });
    } else {
      btn.title = "Save the current account, sign out, and open a fresh sign-in.";
      btn.addEventListener("click", () => openAddModal(p));
    }
    out.push(btn);
  }
  return out;
}

function renderChips(p: Platform, accts: Acct[]) {
  const who = $(`who-${p.key}`);
  const chipsHost = $(`chips-${p.key}`);
  const cur = accts.find((a) => a.current);
  if (cur) who.innerHTML = `signed in as <b>${escapeHtml(dispName(p, cur))}</b>`;
  else if (accts.length) who.textContent = "no active session";
  else who.textContent = "no saved accounts";

  chipsHost.innerHTML = "";
  if (!accts.length) {
    const empty = document.createElement("div");
    empty.className = "empty";
    empty.textContent = `No ${p.name} accounts saved yet. Click “Add account” to save the current one, sign out, and sign into another.`;
    chipsHost.appendChild(empty);
    for (const b of actionButtons(p)) chipsHost.appendChild(b);
    return;
  }

  accts.forEach((a) => {
    const chip = document.createElement("div");
    chip.className = "chip" + (a.current ? " current" : "");
    chip.title = a.current ? "Active session" : "Click to switch";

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
    bot.textContent = a.current ? "active now" : a.sub;
    metaEl.append(top, bot);
    chip.append(ava, metaEl);

    if (!a.current) {
      const rm = document.createElement("span");
      rm.className = "remove";
      rm.textContent = "✕";
      rm.title = "Forget this account locally";
      rm.addEventListener("click", (e) => { e.stopPropagation(); void removeAccount(p, a); });
      chip.appendChild(rm);
      chip.addEventListener("click", () => void switchTo(p, a));
    }
    chipsHost.appendChild(chip);
  });
  for (const b of actionButtons(p)) chipsHost.appendChild(b);
}

async function refreshAll() {
  numbered = [];
  lastAccts.clear();
  const results = await Promise.all(
    PLATFORMS.map(async (p) => ({ p, accts: await loadPlatform(p).catch(() => [] as Acct[]) }))
  );
  refreshStateful();
  for (const { p, accts } of results) {
    lastAccts.set(p.key, accts);
    for (const a of accts) if (!a.current) numbered.push({ p, a });
  }
  numbered = numbered.slice(0, 9);
  document.querySelectorAll(".chip .key").forEach((el) => el.remove());
  for (let i = 0; i < numbered.length; i++) {
    const { p } = numbered[i];
    const chip = $(`chips-${p.key}`).querySelector<HTMLElement>(".chip:not(.current):not([data-badged])");
    if (chip) {
      chip.dataset.badged = "1";
      const key = document.createElement("span");
      key.className = "key";
      key.textContent = String(i + 1);
      chip.appendChild(key);
    }
  }
  if ($("view-manage").classList.contains("active")) renderManage();
  setStatus("");
}

// ---------- switch ----------

function showOverlay(p: Platform, from: Acct | undefined, to: Acct) {
  const ov = $("overlay");
  ov.style.setProperty("--acc", p.color);
  ($("ov-from") as HTMLElement).textContent = from ? initials(dispName(p, from)) : "--";
  ($("ov-to") as HTMLElement).textContent = initials(dispName(p, to));
  $("ov-label").textContent = `Switching ${p.name}…`;
  $("ov-steps").textContent = "Closing…";
  ($("ov-fill") as HTMLElement).style.width = "20%";
  ov.classList.add("show");
}

async function switchTo(p: Platform, target: Acct) {
  if (busy || target.current) return;
  busy = true;
  const from = (lastAccts.get(p.key) || []).find((a) => a.current);
  showOverlay(p, from, target);
  try {
    await step(`Closing ${p.name}…`, 40);
    const relaunch = settings.relaunch_after_switch;
    const payload: any = p.key === "steam" ? { steamId64: target.id, relaunch } : { uid: target.id, relaunch };
    await invoke(p.switchCmd, payload);
    await step("Relaunching…", 90);
    await new Promise((r) => setTimeout(r, 500));
    $("overlay").classList.remove("show");
    setStatus(`Now signed in as ${dispName(p, target)}`);
    await refreshAll();
  } catch (e) {
    $("overlay").classList.remove("show");
    setStatus(`Switch failed: ${e}`, "error");
  } finally {
    busy = false;
  }
}

async function step(text: string, pct: number) {
  $("ov-steps").textContent = text;
  ($("ov-fill") as HTMLElement).style.width = pct + "%";
}

async function removeAccount(p: Platform, a: Acct) {
  if (busy) return;
  if (!confirm(`Forget “${dispName(p, a)}” locally?\nThis only removes the saved session snapshot; it does not sign you out of ${p.name}.`)) return;
  try {
    const payload: any = p.key === "steam" ? { steamId64: a.id } : { uid: a.id };
    await invoke(p.removeCmd, payload);
    setStatus(`Forgot ${dispName(p, a)}.`);
    await refreshAll();
  } catch (e) {
    setStatus(`Remove failed: ${e}`, "error");
  }
}

// ---------- add modal: capture (Epic) or signout (Steam) ----------

function openAddModal(p: Platform) {
  if (!p.addNew) return;
  const modal = $("modal");
  modal.style.setProperty("--acc", p.color);
  $("modal-title").textContent = `Add a ${p.name} account`;
  const body = $("modal-body");

  if (p.addMode === "signout") {
    body.innerHTML = `
      <div class="step" id="add-step1">
        <div class="num">1</div>
        <div style="flex:1">
          <h4>Sign out &amp; open ${p.name}</h4>
          <p>We'll sign you out of the current account and open ${p.name} on its login screen. You then sign into the other account yourself — AccSwitch never sees your password.</p>
          <div class="modal-row" style="margin-top:8px"><button class="btn primary" id="add-open">Sign out &amp; open ${p.name}</button></div>
        </div>
      </div>
      <div class="step dim" id="add-step2">
        <div class="num">2</div>
        <div style="flex:1">
          <h4>Sign in, then refresh</h4>
          <p>Once ${p.name} has the new account logged in (with “Remember me”), pull it in here.</p>
          <div class="modal-row" style="margin-top:8px"><button class="btn primary" id="add-refresh">Refresh accounts</button></div>
        </div>
      </div>`;
  } else {
    body.innerHTML = `
      <div class="step" id="add-step1">
        <div class="num">1</div>
        <div style="flex:1">
          <h4>Sign out &amp; open ${p.name}</h4>
          <p>We'll save the current account, sign you out, and reopen ${p.name} on its login screen. You enter your password there — AccSwitch never sees it.</p>
          <div class="modal-row" style="margin-top:8px"><button class="btn primary" id="add-open">Sign out &amp; open ${p.name}</button></div>
        </div>
      </div>
      <div class="step dim" id="add-step2">
        <div class="num">2</div>
        <div style="flex:1">
          <h4>Name this account</h4>
          <p>Once you're signed in, give it a label and we'll snapshot the session.</p>
          <div class="modal-row" style="margin-top:8px">
            <input id="add-name" placeholder="e.g. main, alt, work…" />
            <button class="btn primary" id="add-save">Save</button>
          </div>
        </div>
      </div>`;
  }
  modal.classList.add("show");

  const step1 = $("add-step1"), step2 = $("add-step2");
  $("add-open").addEventListener("click", async () => {
    try {
      setStatus(`Signing out of ${p.name} and opening it…`, "busy");
      await invoke(p.addNew!, { relaunch: true });
      step1.classList.add("dim");
      step2.classList.remove("dim");
      const focusEl = $("add-name") as HTMLInputElement | null;
      if (focusEl) focusEl.focus();
      setStatus(`Sign into ${p.name} now, then ${p.addMode === "capture" ? "name and save" : "refresh"}.`);
    } catch (e) {
      setStatus(`Could not open ${p.name}: ${e}`, "error");
    }
  });

  if (p.addMode === "capture") {
    $("add-save").addEventListener("click", async () => {
      const name = ($("add-name") as HTMLInputElement).value.trim();
      try {
        setStatus(`Saving ${p.name} session…`, "busy");
        await invoke(p.saveCurrent!, { name });
        closeAddModal();
        setStatus(`Saved ${name || p.key}.`);
        await refreshAll();
      } catch (e) {
        setStatus(`Save failed: ${e}`, "error");
      }
    });
  } else {
    $("add-refresh").addEventListener("click", async () => {
      closeAddModal();
      setStatus(`Refreshing ${p.name}…`, "busy");
      await refreshAll();
    });
  }
}

function closeAddModal() {
  $("modal").classList.remove("show");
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
      empty.textContent = `No saved ${p.name} accounts.`;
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
      input.title = `Override display name (blank = ${a.name})`;
      const idSub = document.createElement("div");
      idSub.className = "id";
      idSub.textContent = a.id.length > 16 ? a.id.slice(0, 16) + "…" : a.id;
      const tag = document.createElement("div");
      tag.className = "tag" + (a.current ? " cur" : "");
      tag.textContent = a.current ? "in use" : p.name;

      const commit = async () => {
        const v = input.value.trim();
        try {
          meta = await invoke<Meta>("set_label", { platform: p.key, id: a.id, label: v });
          ava.textContent = initials(dispName(p, a));
          setStatus(v ? `Renamed to “${v}”.` : "Name reset.");
        } catch (e) {
          setStatus(`Rename failed: ${e}`, "error");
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

async function renderSettings() {
  const host = $("settings-grid");
  host.innerHTML = "";

  const onSwitch = card("On switch", "OnSwitchIcon");
  onSwitch.appendChild(toggleRow("Relaunch the client after swapping", settings.relaunch_after_switch, (v) => update({ relaunch_after_switch: v })));

  const windows = card("Windows", "LaunchOnBootIcon");
  const bootOn: boolean = await invoke<boolean>("autostart_is_enabled").catch(() => false);
  windows.appendChild(toggleRow("Launch AccSwitch on boot", bootOn, async (v) => {
    try {
      await invoke(v ? "autostart_enable" : "autostart_disable");
      setStatus(v ? "Will start on boot." : "Removed from boot.");
    } catch (e) {
      setStatus(`Failed: ${e}`, "error");
    }
  }));

  const curVer = await getVersion().catch(() => "0.0.1");
  const updates = card("Updates", "UpdateIcon");
  const info = await invoke<ReleaseInfo>("get_release_info").catch(() => null);
  const vrow = document.createElement("div");
  vrow.className = "version-row";
  if (!info || !info.fetched) {
    vrow.innerHTML = `<span>Current: <b>v${curVer}</b></span><span class="dim">couldn't reach GitHub</span>`;
  } else if (info.update_available) {
    vrow.innerHTML = `<span>Current: <b>v${info.current_version}</b></span><span class="acc">v${info.latest_version} available</span>`;
  } else {
    vrow.innerHTML = `<span>Current: <b>v${info.current_version}</b></span><span class="dim">up to date</span>`;
  }
  updates.appendChild(vrow);

  if (info && info.update_available) {
    const installBtn = document.createElement("button");
    installBtn.className = "btn primary";
    installBtn.textContent = "Download & install update";
    installBtn.addEventListener("click", () => void doUpdate());
    updates.appendChild(installBtn);
  }

  const notesCard = card("Patch notes", "PatchNotesIcon");
  const notesBox = document.createElement("div");
  notesBox.className = "patchnotes";
  notesBox.textContent = info && info.notes
    ? info.notes
    : (info ? "No patch notes for this release." : "Patch notes will appear here once a release is published.");
  notesCard.appendChild(notesBox);

  const hotkeys = card("Hotkeys", "HotkeysIcon");
  hotkeys.appendChild(hotkeyEditRow(
    "Open / hide panel",
    () => (settings.keybinds.show_hide ? prettyCombo(settings.keybinds.show_hide) : "Disabled"),
    (combo) => invoke<Keybinds>("set_keybind", { key: "show_hide", value: combo }),
    "Global hotkey that surfaces the panel from anywhere. Click, then press a chord. Backspace disables it.",
  ));
  hotkeys.appendChild(hotkeyEditRow(
    "Quick switch",
    () => quickSwitchLabel(settings.keybinds.quick_switch),
    async (combo) => {
      if (combo.length !== 1 || !/[1-9]/.test(combo)) throw new Error("pick a digit 1–9");
      return invoke<Keybinds>("set_keybind", { key: "quick_switch", value: combo });
    },
    "Press a digit to set the start of the 1–9 quick-switch row.",
  ));
  hotkeys.appendChild(hotkeyEditRow(
    "Hide window",
    () => prettyCombo(settings.keybinds.hide_window),
    (combo) => invoke<Keybinds>("set_keybind", { key: "hide_window", value: combo }),
    "Key that hides the panel back to the tray.",
  ));
  const resetBtn = document.createElement("button");
  resetBtn.className = "btn subtle";
  resetBtn.style.alignSelf = "flex-start";
  resetBtn.textContent = "Reset to defaults";
  resetBtn.addEventListener("click", async () => {
    try {
      settings = { ...settings, keybinds: await invoke<Keybinds>("reset_keybinds") };
      setStatus("Keybinds reset to defaults.");
      void renderSettings();
    } catch (e) {
      setStatus(`Reset failed: ${e}`, "error");
    }
  });
  hotkeys.appendChild(resetBtn);

  const data = card("Stored data", "StoredDataIcon");
  const text = document.createElement("div");
  text.className = "text";
  text.textContent = "AccSwitch keeps each client's local session files only — no passwords, no tokens leave this PC.";
  data.appendChild(text);
  const dataRow = document.createElement("div");
  dataRow.className = "srow";
  const openBtn = document.createElement("button");
  openBtn.className = "btn";
  openBtn.textContent = "Open data folder";
  openBtn.addEventListener("click", () => void invoke("open_data_dir").catch((e) => setStatus(`Failed: ${e}`, "error")));
  const wipeBtn = document.createElement("button");
  wipeBtn.className = "btn";
  wipeBtn.style.borderColor = "var(--danger-border)";
  wipeBtn.style.color = "var(--danger)";
  wipeBtn.textContent = "Wipe all sessions";
  wipeBtn.addEventListener("click", async () => {
    if (!confirm("Wipe every saved account session for all platforms?\nThis cannot be undone.")) return;
    try {
      await invoke("wipe_all_sessions");
      setStatus("Wiped all saved sessions.");
      await refreshAll();
    } catch (e) {
      setStatus(`Wipe failed: ${e}`, "error");
    }
  });
  dataRow.append(openBtn, wipeBtn);
  data.appendChild(dataRow);

  const streamdeck = card("Stream Deck", "HotkeysIcon");
  const remote = await invoke<RemoteStatus>("get_remote_status").catch(() => ({ enabled: false, running: false, port: 0 } as RemoteStatus));
  settings.remote_control.enabled = remote.enabled;
  streamdeck.appendChild(toggleRow("Enable external control (loopback)", remote.enabled, async (v) => {
    try {
      const port = settings.remote_control.port || 0;
      const st = await invoke<RemoteStatus>("set_remote_control", { enabled: v, port });
      settings.remote_control.enabled = st.enabled;
      setStatus(st.running ? `Control API running on 127.0.0.1:${st.port}.` : "Control API off.");
      void renderSettings();
    } catch (e) {
      setStatus(`Failed: ${e}`, "error");
      void renderSettings();
    }
  }));
  const remoteInfo = document.createElement("div");
  remoteInfo.className = "text";
  remoteInfo.style.lineHeight = "1.55";
  remoteInfo.textContent = remote.running
    ? `Running on 127.0.0.1:${remote.port}. Install the AccSwitch Stream Deck plugin and it will discover AccSwitch automatically.`
    : "Off. Enable to let the AccSwitch Stream Deck plugin switch accounts while the panel is in the tray. Loopback only; no remote access.";
  streamdeck.appendChild(remoteInfo);

  host.append(onSwitch, windows, updates, notesCard, hotkeys, data, streamdeck);
}

async function doUpdate() {
  try {
    setStatus("Checking for update…", "busy");
    const upd = await checkForUpdate();
    if (!upd) { setStatus("You're on the latest version."); void renderSettings(); return; }
    setStatus(`Downloading v${upd.version}…`, "busy");
    await upd.downloadAndInstall();
    setStatus("Update installed — restarting…");
    await relaunch();
  } catch (e) {
    setStatus(`Update failed: ${e}`, "error");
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
  tg.innerHTML = `<span class="off">OFF</span><span class="on">ON</span>`;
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
  field.textContent = "Press keys…";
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
        .catch((err) => { setStatus(`Keybind not saved: ${err}`, "error"); finish(true); });
      return;
    }
    const combo = recordCombo(e);
    if (!combo) return; // a bare modifier — keep listening for the full chord
    onSave(combo)
      .then((kb) => { settings = { ...settings, keybinds: kb }; finish(false); })
      .catch((err) => { setStatus(`Keybind not saved: ${err}`, "error"); finish(true); });
  };

  window.addEventListener("keydown", onKey, true);
}

async function update(patch: Partial<Settings>) {
  settings = { ...settings, ...patch };
  try {
    await invoke("save_settings_cmd", { settings });
  } catch (e) {
    setStatus(`Could not save setting: ${e}`, "error");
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
      <div><div class="tn">${p.name}</div><div class="ts">${on ? "detected" : "not installed"}</div></div>`;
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

    // Configurable hide-to-tray key (ignored while typing in a field).
    if (!inField && eventMatchesCombo(e, settings.keybinds.hide_window)) {
      e.preventDefault();
      void getCurrentWindow().hide();
      return;
    }

    // Configurable quick-switch digit row.
    if (!inField) {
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

  try { settings = { ...DEFAULT_SETTINGS, ...(await invoke<Settings>("get_settings")) }; } catch { /* defaults */ }
  try { meta = await invoke<Meta>("get_meta"); } catch { /* defaults */ }

  // A switch triggered externally (Stream Deck plugin) bumps the webview to refresh.
  void listen("remote-refresh", () => { void refreshAll(); });

  setStatus("Loading…", "busy");
  await refreshAll();
  await maybeShowWelcome();
});
