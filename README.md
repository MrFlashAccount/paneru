<p align="center">
  <img src="./assets/icons/AppIcon.svg" width="212" height="212" alt="Paneru app icon">
</p>

<h1 align="center">
  Paneru
</h1>

**Build a workspace wider than your MacBook.**

*An ultrawide workspace. No ultrawide monitor.*

Paneru turns the windows you choose into one horizontal strip that can extend beyond the built-in display. Each managed window can use 150% or 200% of the display width, and you pan across the whole strip with `Option` + two-finger trackpad scroll.

It is built for laptop-first professionals working while traveling, from cafés, hotels, coworking spaces, or anywhere away from a desk. A wide editor, research view, document, or canvas can keep its useful width without carrying an external display.

Paneru does not add pixels or show the entire strip at once. It treats the physical display as a viewport over a wider working surface. Only windows you opt in are managed; everything else continues to behave like an ordinary macOS window.

## How it works

- **Build one horizontal strip.** Opt in windows individually—manually or through rules. Paneru leaves everything else alone.
- **Give each window the width it needs.** Fresh-install presets include 150% and 200% of the usable display width.
- **Pan across the whole workspace.** Hold `Option` and scroll to move through the strip, including both edges of an oversized window. Adding another window does not resize the windows already there.

Paneru has no Dock icon or main window. Daily controls live in the menu bar, with configured shortcuts shown using native macOS menu equivalents.

## Install

1. Download `Paneru-<version>.dmg` from the [latest release](https://github.com/MrFlashAccount/paneru/releases/latest).
2. Open the DMG and drag `Paneru.app` to `/Applications`.
3. Open Paneru. It will appear in the menu bar.

The downloadable app requires an Apple Silicon Mac running macOS 26 or later.

Current releases are ad-hoc signed and not Apple-notarized, so macOS may warn on first launch. Control-click `Paneru.app` in Applications and choose **Open**. See [Troubleshooting](#troubleshooting) if it is still blocked.

## Grant Accessibility access

Paneru needs Accessibility permission to move and resize windows.

1. Click the Paneru icon with the yellow dot in the menu bar and choose **Open Accessibility Settings…**.
2. In **System Settings → Privacy & Security → Accessibility**, turn on Paneru. If it is missing, drag the app icon from the floating guide into the list, or click `+` to select the app.
3. Confirm the change in macOS. The guide closes and Paneru resumes automatically once macOS reports access.

If you revoke access, Paneru pauses window management and releases its shortcuts and gestures. The menu still offers troubleshooting, updates, Launch at Login, and Quit. Settings only open on request. If a system prompt interrupts a drag, return to Settings to retry. Otherwise, closing the guide or switching away from Settings dismisses it; choose **Open Accessibility Settings…** to show it again.

If Paneru is already enabled but access does not take effect, select the old entry, remove it with `−`, then add the running copy again and turn it on. **Troubleshooting… → Show Paneru in Finder** reveals the exact app to select.

## Your first oversized window

1. Focus the window you want to control.
2. Open Paneru in the menu bar and choose **Toggle Managed**, or press `⌃⌥⌘M`.
3. Choose **150%** or **200%** under **Window width**. On a fresh install, the shortcuts are `⌃⌥⌘4` and `⌃⌥⌘5`.
4. Hold `Option` (`⌥`) and scroll with two fingers. The strip slides across the display, revealing the rest of the oversized window.
5. Toggle more windows into managed mode to build a multi-window strip.

Use **Center Window** (`⌃⌥⌘C`) to bring the focused managed window back to the center. Toggle a window out of managed mode to return it to its captured pre-management frame when that frame is available.

## Daily use

The fresh-install configuration provides these menu actions and shortcuts:

| Action | Shortcut |
| --- | --- |
| Toggle the focused window in or out of the strip | `⌃⌥⌘M` |
| Set width to 50%, 75%, 100%, 150%, or 200% | `⌃⌥⌘1`–`⌃⌥⌘5` |
| Center the focused managed window | `⌃⌥⌘C` |
| Move the focused window left or right | `⌃⌥⌘←` / `⌃⌥⌘→` |
| Pan through the strip | `⌥` + scroll |
| Quit Paneru | `⌃⌥⌘Q` |

Menu commands apply to the window that was focused immediately before you opened the menu. Width and centering actions stay disabled until that window is managed.

The menu bar icon reflects the selected window's state: managed, unmanaged, or no manageable window. A yellow dot on the Paneru app icon means window management is paused until you grant Accessibility access.

Paneru saves managed layout state by default. It restores window order, widths—including oversized ratios—and strip position when Paneru or a managed application restarts. A one-off **Toggle Managed** choice is restored from saved strip membership; explicitly switching the window out of Managed Mode removes its durable slot, and static `manage = false` or `floating = true` rules still take precedence. Missing windows are omitted from the live strip without blocking startup and return to their saved slot when relaunched.

Native macOS tab groups remain usable. Paneru infers a new tab when a same-app window shares the existing window's frame; set `disable_native_tabs = true` if that heuristic groups unrelated windows.

The default `Option` + scroll path does not take over macOS's three-finger Space-switching gesture.
Ordinary cursor movement is not observed by default; `focus_follows_mouse = true` explicitly enables the global mouse-move listener.

## Configure Paneru

If no supported configuration exists, Paneru creates `$XDG_CONFIG_HOME/paneru/paneru.toml`, usually:

```text
~/.config/paneru/paneru.toml
```

It also recognizes `~/.paneru`, `~/.paneru.toml`, `$XDG_CONFIG_HOME/paneru/paneru.toml`, and an existing file selected through `$PANERU_CONFIG`. Changes are reloaded while Paneru is running.

Use the [Configuration Guide](./CONFIGURATION.md) to change width presets, scroll sensitivity and direction, paging and sticky snapping, shortcuts, window rules, session restore, displays, or optional virtual workspaces.

## Updates and startup

Paneru checks its signed Sparkle update feed automatically. Choose **Check for Updates…** in the menu bar to check immediately.

**Launch at Login** registers the installed app through macOS. If approval is required, Paneru opens **System Settings → General → Login Items**.

Because current releases do not use a stable Developer ID signature, macOS may require Accessibility approval again after an update. Removing the stale Accessibility entry and adding the installed app again repairs that state.

## Troubleshooting

### Menu actions are disabled

Focus a normal application window and reopen the Paneru menu. Choose **Toggle Managed** before using width or centering actions. Panels, popovers, and some non-standard windows may require an explicit `manage = true` [window rule](./CONFIGURATION.md#6-window-rules-windows).

### macOS still blocks the app

First control-click Paneru in Applications and choose **Open**. If you trust the downloaded release and macOS still refuses to launch it, remove the quarantine attribute once:

```shell
xattr -dr com.apple.quarantine /Applications/Paneru.app
```

### Accessibility stops working after an update

Open **System Settings → Privacy & Security → Accessibility**, remove the existing Paneru entry, add `/Applications/Paneru.app` again, and enable it.

### Windows jump between horizontally arranged displays

Paneru keeps off-screen windows just beyond the current display. macOS may relocate those windows onto a neighboring display when displays are arranged side by side. Arranging secondary displays above or below the main display avoids that conflict. The `horizontal_mouse_warp` option can preserve a horizontal-feeling cursor flow with that arrangement.

### A thin edge of an off-screen window remains visible

This is intentional. macOS can relocate windows that are completely off-screen, so Paneru leaves a small sliver at the display edge. Configure it with `sliver_width` and `sliver_height`.

## Build from source

You need Rust and the Xcode Command Line Tools. The build script downloads Sparkle, builds the host architecture, packages a real app bundle, and ad-hoc signs it:

```shell
git clone https://github.com/MrFlashAccount/paneru.git
cd paneru
./scripts/build-app.sh
open .build/release/Paneru.app
```

Useful validation commands:

```shell
cargo check --all-targets --locked
cargo clippy --bin paneru --locked -- -D warnings
cargo test --all-targets --locked -- --test-threads=1
```

For implementation details, see the [Architecture Guide](./ARCHITECTURE.md).

## Acknowledgements

This fork builds on the original [Paneru](https://github.com/karinushka/paneru) by Karinushka.

The sliding-strip interaction is inspired by [niri](https://github.com/YaLTeR/niri) and [PaperWM.spoon](https://github.com/mogenson/PaperWM.spoon). The macOS window-management architecture draws inspiration from [yabai](https://github.com/koekeishiya/yabai).

Paneru is available under the [MIT License](./LICENSE.txt).
