<img src="assets/logo.png" width="96" alt="DynamicWindows logo">

# DynamicWindows

[Tiếng Việt](README.md) · **English**

A liquid glass Dynamic Island and dock for Windows 11. Free, open source, written in Rust and drawn directly on the GPU. The interface is available in English and Vietnamese.

## Install

Download `DynamicWindows-Setup.exe` from the [latest release](https://github.com/HungBB-1808/DynamicWindow/releases/latest) and open it. It installs to `%LOCALAPPDATA%\Programs\DynamicWindows` for your account only, so it needs no administrator rights. To update, open the newer installer.

Requires Windows 11, or Windows 10 version 2004 or later (not thoroughly tested on Windows 10).

The installer is not code-signed yet, so Windows SmartScreen may warn you, and Smart App Control blocks it when turned on. See the [code signing policy](CODE_SIGNING.md).

### What it changes in Windows

- The dock takes the place of the Windows taskbar while the program runs. Choose **Off** under **Dock** in Settings to keep the taskbar. The taskbar comes back when you quit, and a small guard process restores it if the program is killed.
- It can start with Windows. The installer asks, and Settings can change it.
- With three or more input languages, it handles Windows + Space so that every language gets its turn. This can be turned off.

### Uninstall

Settings → Apps → Installed apps → DynamicWindows → Uninstall. A checkbox also deletes your settings and logs.

## Features

- **Island**: time and date, battery, the song that is playing, volume and brightness, and timers. It hides for full-screen apps and shrinks to a droplet when you drag it up.
- **Dock**: your pinned and running apps, app search, quick settings for Wi-Fi, Bluetooth, volume and brightness, a notification panel with a calendar, input languages, and background apps. Windows flow out of their icons and back. Right-click an app for its own tasks, recent files, **Run as administrator**, file location and more. Hover over an icon for live window previews, or drop files on it to open them with that app. The Windows key opens the app panel, which also has the power button (**Ctrl + Esc** still opens the Windows Start menu).
- **Messages**: new messages from Messenger, Zalo and other chat apps show on the island for three seconds. Reply there when the app allows it.
- **Drag and drop**: drop files, images or text on the island to park them, save them, start an email, or send them to a recent Messenger or Zalo chat you pick. It sends only when the window, the recipient and the message box all match your choice.
- **Liquid or frosted glass** on the island, dock and panels.

The [Vietnamese README](README.md) describes everything in detail.

## Privacy

No account, no analytics, no ads. It checks GitHub once a day for a new version, which can be turned off. See the [privacy policy](PRIVACY.md).

## Build

`cargo run --release` with Rust `x86_64-pc-windows-gnu` and MinGW-w64. Releases are built by [GitHub Actions](.github/workflows/build.yml).

## Code signing policy

See [CODE_SIGNING.md](CODE_SIGNING.md).

## License

[MIT](LICENSE). Licenses of bundled libraries are in [THIRD-PARTY.txt](THIRD-PARTY.txt).

The Messenger, Facebook, Gmail and Zalo names and logos belong to their owners and are used only to identify those apps. This project is not affiliated with those companies.
