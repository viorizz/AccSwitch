# AccSwitch

A fast, minimal, privacy-first **account switcher for Steam and Epic Games** on Windows.

Built with [Tauri v2](https://tauri.app) (Rust core + lightweight webview). It swaps each
client's own local session files to change accounts — **no passwords or tokens are ever
stored, read, or transmitted** by AccSwitch.

![AccSwitch in action](gif/readmeshowoff.gif)

## Download

Grab the installer from the
[**GitHub Releases**](https://github.com/viorizz/AccSwitch/releases/latest) page —
download `AccSwitch_*_x64-setup.exe`, run it, done. The app updates itself from there.

## Requirements

- **Windows 10 or 11 (64-bit)** with the Evergreen [WebView2 runtime](https://developer.microsoft.com/microsoft-edge/webview2/)
  (preinstalled on up-to-date systems; the installer sets it up if missing).
- **No administrator rights needed.** Everything AccSwitch touches lives in your own user
  profile — `%AppData%`, `%LocalAppData%`, and `HKCU` registry keys. It only ever *reads*
  machine-wide (`HKLM`) keys to locate the clients.

## Why not just use TcNo-Acc-Switcher?

Honestly, you can — it's the project that inspired this one (see [Credits](#credits)) and
supports far more platforms. AccSwitch exists because it's **deliberately scoped to two
platforms**, ships a **small Rust/Tauri binary instead of .NET + a bundled browser**, and
stays out of your way: tray icon, 1–9 hotkeys, done.

**Why no Discord?** Discord isn't included — its native account switching already covers
this well. Its session storage is undocumented internals that can change without notice,
so a third-party switcher there is more support risk than value. (The code is kept in the
repo behind a `discord` build flag, in case that ever changes.)

## Features

- **Steam** — rewrites `loginusers.vdf` + the `AutoLoginUser` registry value, then relaunches.
- **Epic Games** — swaps the new launcher's `auth` files + its Credential Manager entry.
- Per-platform account chips, **1–9 quick-switch** keys, custom dark UI with your own icons.
- **Pin** up to 3 accounts per platform to keep them first.
- Lives in the **tray**; **Ctrl+Space** surfaces the panel; close/Esc hide to tray.
- **Sign out & open** flow to add new accounts easily — your current session is snapshotted
  first, so signing out never loses an account.
- **English, French and German** UI. Strings live in `src/locales/*.json`; to add a language,
  translate a copy of `en.json` and register it in `src/i18n.ts` and `src-tauri/src/i18n.rs`.
- **Launch on boot**, **in-app updater** with patch notes pulled from GitHub releases.

## Privacy

AccSwitch only ever moves files, registry values and credentials that Steam, Epic, and Discord created
themselves. It never touches login forms, passwords, 2FA codes, or auth tokens beyond
copying the client's cached session bytes verbatim and reading which account they belong
to. Credential Manager entries are DPAPI-encrypted when saved. Everything stays local — no cloud sync,
no telemetry (the telemetry seam exists but is disabled by default).

## Build

Requirements: [Rust](https://rustup.rs), Node.js 20+, and the
[Tauri v2 prerequisites](https://v2.tauri.app/start/prerequisites/) for Windows.

```bash
npm install
npm run tauri dev      # develop
npm run tauri build    # produce the NSIS installer
```

## Credits

AccSwitch's account-switching mechanics are based on the excellent
[**TcNo-Acc-Switcher**](https://github.com/TcNoTC/TcNo-Acc-Switcher) by TechNobo.
Much of the platform file/registry research and the freeze/swap model derive from that
project. AccSwitch is an independent reimplementation in Rust/Tauri, scoped to
Steam and Epic Games.

## License

Copyright © 2026 AccSwitch contributors.

This program is free software: you can redistribute it and/or modify it under the terms of
the **GNU General Public License as published by the Free Software Foundation, either
version 3 of the License, or (at your option) any later version.** See [LICENSE](./LICENSE).
