# AccSwitch

A fast, minimal, privacy-first **account switcher for Steam, Epic Games and Discord** on Windows.

Built with [Tauri v2](https://tauri.app) (Rust core + lightweight webview). It swaps each
client's own local session files to change accounts — **no passwords or tokens are ever
stored, read, or transmitted** by AccSwitch.

## Features

- **Steam** — rewrites `loginusers.vdf` + the `AutoLoginUser` registry value, then relaunches.
- **Epic Games** — swaps `GameUserSettings.ini` + the `AccountId` registry value.
- **Discord** — swaps the `Local Storage\leveldb` session (reads username/id from
  `MultiAccountStore` via a pure-Rust LevelDB reader).
- Per-platform account chips, **1–9 quick-switch** keys, custom dark UI with your own icons.
- Lives in the **tray**; **Ctrl+Space** surfaces the panel; close/Esc hide to tray.
- **Sign out & open** flow to add new accounts easily.
- **Launch on boot**, **in-app updater** with patch notes pulled from GitHub releases.

## Privacy

AccSwitch only ever moves files and registry values that Steam, Epic, and Discord created
themselves. It never touches login forms, passwords, 2FA codes, or auth tokens beyond
copying the client's cached session bytes verbatim. Everything stays local — no cloud sync,
no telemetry (the telemetry seam exists but is disabled by default).

## Credits

AccSwitch's account-switching mechanics are based on the excellent
[**TcNo-Acc-Switcher**](https://github.com/TcNoTC/TcNo-Acc-Switcher) by TechNobo.
Much of the platform file/registry research and the freeze/swap model derive from that
project. AccSwitch is an independent reimplementation in Rust/Tauri, scoped to
Steam, Epic Games, and Discord.

## License

Copyright © 2026 AccSwitch contributors.

This program is free software: you can redistribute it and/or modify it under the terms of
the **GNU General Public License as published by the Free Software Foundation, either
version 3 of the License, or (at your option) any later version.** See [LICENSE](./LICENSE).

## Build

Requirements: [Rust](https://rustup.rs), Node.js 20+, and the
[Tauri v2 prerequisites](https://v2.tauri.app/start/prerequisites/) for Windows.

```bash
npm install
npm run tauri dev      # develop
npm run tauri build    # produce the NSIS installer
```
