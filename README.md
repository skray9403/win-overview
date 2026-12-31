# WinOverview (Rust / Windows 11 Edition)

A clean-room, native Rust port of [valinet/WinOverview](https://github.com/valinet/WinOverview) modernized for **Windows 11** with the **GNOME 48+ Activities Overview** look and workflow—with **zero DLL injection** and **zero `explorer.exe` / `RuntimeBroker.exe` hooks**.

## Features

- **GNOME Shell Window Layout Engine**: Direct Rust port of GNOME Shell's `workspace.js` slot-packing algorithm (`src/layout.rs`), choosing the optimal row count and scale to minimize travel distance and maximize screen fill.
- **VSync-Locked DWM Live Thumbnails**: Hardware-accelerated `DwmRegisterThumbnail` previews animated smoothly via `QueryPerformanceCounter` + `DwmFlush()` with cubic ease-out.
- **GNOME 48+ Adwaita Dark Visuals**: Direct2D + DirectWrite fullscreen overlay featuring the `#1E1E1E` overview canvas, rounded workspace frame (`#2B2B2B`), Adwaita blue (`#3584E4`) hover/focus ring, floating window title pills, and hover close (`×`) buttons.
- **Instant Type-to-Search**: Start typing anywhere in the Overview to filter open windows, search Start Menu apps, or evaluate quick math expressions (`Enter` focuses, launches, or copies the calculation result).
- **Top-Left Hot Corner + Super Key**: Built-in top-left hot corner with fullscreen app/game detection, plus optional single-tap `Win` (Super) key override (combos like `Win+E`, `Win+R`, `Win+Tab` keep working normally).
- **Workspace Controls & Floating Dash**: Quick virtual desktop switcher (`<` / `>` / `+`) at the top and a floating Adwaita Dash dock at the bottom showing running apps with active indicator dots.
- **No Process Injection**: Runs as a single portable `WinOverview.exe` in user space.

## Default Shortcuts

| Action | Trigger |
| :--- | :--- |
| Toggle Overview | Single tap `Win` (Super) or top-left **Hot Corner** or `Ctrl + Alt + Space` |
| Type-to-Search | Just start typing while Overview is open |
| Navigate Windows / Results | `Arrow` keys or `Tab`, `Enter` to activate |
| Close Hovered Window | Click `×` badge or middle-click thumbnail |
| Dismiss Overview | `Esc`, click empty backdrop, or tap `Win` again |

## Configuration

A config file is automatically created on first run at `%APPDATA%\win-overview\config.toml`. You can also toggle the Hot Corner and Super key from the system tray icon.

## Building

Built automatically on Windows via GitHub Actions (`windows-latest`):

```powershell
cargo build --release
```
