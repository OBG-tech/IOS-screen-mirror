# <center> IOS-Screen-Mirror

<p align="center">
  <img src="assets/icon.png" alt="ios-screen-mirror icon" width="128">
</p>

<p align="center">
  <strong>English</strong> | <a href="README.zh-CN.md">简体中文</a>
</p>

Receive **AirPlay screen mirroring** from an iPhone or iPad on a Windows PC: open **Control Center → Screen Mirroring** on iOS, select your PC, and its screen and audio will appear on Windows.

The project focuses on **low resource usage**: decoding and scaling use the GPU's dedicated video hardware, idle CPU usage is effectively zero, and the impact on games, video editing, and other applications running at the same time is kept to a minimum.

> **Current release: v0.0.2.** Video and audio streaming have been verified on Windows, with controlled latency and quality and relatively low performance overhead.

## Features

- Automatically discoverable by iOS **Screen Mirroring** (system mDNS, coexists with Apple Bonjour)
- H.264 up to 1080p60; H.265 up to 4K60 when HEVC hardware decoding is available
- Mirrored audio (AAC-ELD), with output following the system default or a selected device, and hot switching during a session
- A four-digit PIN shown on the PC for first-time device pairing; previously paired devices connect without a PIN
- Optional decode GPU selection (for example, using the integrated GPU on a laptop with discrete graphics); automatic CPU decoding fallback (1080p30) when hardware decoding is unavailable
- System tray and settings window, with Simplified Chinese and English interfaces

Not currently supported: multiple simultaneous senders, audio-only AirPlay, video URL casting, and automatic updates.

## System Requirements

| Item | Requirement |
| --- | --- |
| Receiver | Windows 10 1809+ / Windows 11, x64, DirectX 11-capable GPU |
| Sender | iOS / iPadOS 17 or later |
| H.265 / 4K | HEVC hardware decoding support and Microsoft's **HEVC Video Extensions** from the Microsoft Store |
| Network | The PC and iOS device must be on the same LAN (same subnet) |

## Usage

### Install Directly from a Release Package

1. Open the project's [Releases page](https://github.com/OBG-tech/IOS-screen-mirror/releases) and download the latest `IOS-screen-mirror-<version>-windows-x64-setup.exe`.
2. Run the installer and follow the prompts. Administrator privileges are requested to write to Program Files, create shortcuts, and configure the firewall.
3. After installation, start `ios-screen-mirror` and follow the steps below to connect your iPhone or iPad.

If you prefer not to install the application, download `IOS-screen-mirror-<version>-windows-x64-portable.zip`, extract it, and run `IOS-screen-mirror.exe` directly.

Release packages are not currently code-signed. If Windows SmartScreen displays **Windows protected your PC** or **Unknown publisher**, verify that the file came from this project's Releases page, then click **More info → Run anyway**.

1. Run `IOS-screen-mirror.exe`. The application remains in the system tray and automatically opens the settings window. When started automatically at sign-in, it stays in the tray without opening settings.
2. If prompted that the firewall is not allowing connections, click the notification (or click **Fix** on the settings **About** page) and confirm the UAC prompt.
3. On your iPhone or iPad, open **Control Center → Screen Mirroring** and select your PC's name (the computer name by default).
4. If a PIN appears on the PC, enter it on the iOS device.

Mirror window controls:

| Action | Result |
| --- | --- |
| Double-click the video / F11 | Toggle fullscreen |
| Esc | Exit fullscreen |
| Right-click | Fullscreen, always on top, disconnect |
| Close the window | Disconnect |

The tray context menu can disconnect a session, switch audio output, toggle always-on-top, open settings, and toggle automatic startup. Left-clicking brings the mirror window to the foreground during a session, or opens settings when idle.

### Can't Find the Device or Connect?

- **It worked before but is no longer discoverable**: right-click the tray icon and select **Refresh discovery** (also available on the settings **General** page). This withdraws and re-advertises the AirPlay services with the same name without disconnecting the current session.
- **The current network is Public**: Windows only allows connections on Private networks by default. Change the current Wi-Fi network to **Private** in Windows settings, or select **Use on Public network anyway** in the application settings.
- **Firewall rules are missing**: the tray icon shows a red error. Allow access as described in step 2 above.
- **Multiple network adapters** (VPN, Hyper-V, WSL, or VMware virtual adapters): select the adapter actually connected to your Wi-Fi or wired network on the settings **General** page.
- Logs are located in `%LOCALAPPDATA%\ios-screen-mirror\logs\` and can be opened directly from the settings **About** page.

## Software Architecture

### Process Model

```
IOS-screen-mirror.exe              Main process (resident in the system tray)
├─ Main thread                     Win32 message loop: tray, PIN/confirmation dialogs, mirror window
├─ ipc-server                      Named-pipe service for the settings window and installer
├─ rtsp-listener / session-ctrl    AirPlay control connections (RTSP / HTTP)
├─ video-rx → video-decode → render     Video: decrypt → Media Foundation hardware decode → D3D11 presentation
└─ audio-rx → audio-decode → audio-render   Audio: decrypt → AAC-ELD decode → WASAPI output

IOS-screen-mirror.exe --settings   Settings window (egui child process, opened automatically on normal
                                   startup and on demand thereafter; exits when closed or when the
                                   main process exits or crashes)
```

- No async runtime: only blocking I/O and dedicated threads, with no polling while idle.
- Zero-copy video path: decoded frames remain in VRAM and are scaled by the hardware video processor before presentation.
- The settings window is a separate process that reads and writes configuration exclusively through a named pipe; only the main process writes configuration files. It creates its window only after connecting to the main process and exits when the pipe disconnects, leaving no orphaned windows.

### Module Overview

The project is a Cargo workspace layered by protocol, platform, and interface. Dependencies point downward only, and `app` is the only module that assembles all the components:

```
app ─────────► settings-ui, win-media, win-platform, airplay, aac-eld, ism-common, i18n
settings-ui ─► ism-common, win-platform, i18n
win-media ───► ism-common
ism-common ──► i18n
airplay, aac-eld, win-platform, i18n: no internal dependencies
```

`airplay`, `aac-eld`, `ism-common`, and `i18n` are platform-independent and can be built and tested on any system. The `win-media` and `win-platform` implementations build only on Windows.

| Crate | Responsibility |
| --- | --- |
| [`airplay`](crates/airplay) | Core AirPlay protocol: TXT records, RTSP parsing, `/info`, pair-setup / pair-verify, SRP PIN pairing, FairPlay, session keys, mirror and audio streams, and clock synchronization. Communicates with upper layers through `ReceiverDelegate` callbacks and the `VideoSink` / `AudioSink` interfaces, without depending on any Windows API |
| [`aac-eld`](crates/aac-eld) | AAC-ELD decoding wrapper for fdk-aac |
| [`common`](crates/common) (`ism-common`) | Configuration, trusted device list, runtime status, and IPC message definitions and codecs |
| [`i18n`](crates/i18n) | Compile-time static interface string tables; compilation fails if either language is missing |
| [`win-media`](crates/win-media) | GPU enumeration and decode GPU selection, Media Foundation decoding, D3D11 rendering, WASAPI output and hot switching, and DNS-SD registration |
| [`win-platform`](crates/win-platform) | Firewall rules, registry, named pipes, DPAPI, network category monitoring, single instance, sleep prevention, and crash dumps |
| [`settings-ui`](crates/settings-ui) | egui settings window and IPC client |
| [`app`](crates/app) | Executable: tray, mirror window, dialogs, session orchestration, IPC service, and maintenance CLI |

## Building from Source

### Building on Windows

Rust (stable), Visual Studio Build Tools (MSVC + Windows SDK), and Git are required. Pinned playfair and fdk-aac source code and licenses are included in `third_party\`; no separate download is needed.

```powershell
cargo build --release
```

Output: `target\release\IOS-screen-mirror.exe`. The C runtime is statically linked, so the Visual C++ runtime is not required.

### Cross-compiling from macOS / Linux

Building a complete `IOS-screen-mirror.exe` (including C code, version information, and manifest resources) has been verified on macOS (Apple Silicon).

```bash
brew install llvm                       # Provides clang-cl, llvm-lib, and llvm-rc
cargo install --locked cargo-xwin       # Automatically downloads the MSVC CRT and Windows SDK on first build
rustup target add x86_64-pc-windows-msvc
export PATH="$(brew --prefix llvm)/bin:$PATH"   # Homebrew's LLVM is not added to PATH automatically
cargo xwin build --release --target x86_64-pc-windows-msvc
```

Linking uses Rust's bundled rust-lld; no separate lld installation is required. `LNK4099` warnings about missing libcmt PDB files can be ignored.

### Checks and Tests Only

```bash
cargo test --workspace                                        # Unit tests for platform-independent components
cargo check --workspace --target x86_64-pc-windows-msvc       # Type-check Windows code
```

When checking the Windows target on a non-Windows host, C compilation is skipped automatically; FairPlay and AAC decoding return **unavailable** at runtime, while all other code is checked normally. Set `ISM_SKIP_NATIVE=1` to force this behavior.

## Command-Line Options

| Option | Description |
| --- | --- |
| (none) | Normal startup: remain in the tray and automatically open settings |
| `--tray` | Remain in the tray without opening settings (used for automatic startup) |
| `--settings` | Settings window child process (internal use) |
| `--firewall add [--public]` | Add firewall rules (must run in an administrator process) |
| `--firewall remove` | Remove firewall rules (must run in an administrator process) |
| `--cleanup [--purge]` | Portable version's **Remove system changes** command; `--purge` also deletes settings and pairing information |

## Data Locations

| Location | Contents |
| --- | --- |
| `%APPDATA%\ios-screen-mirror\` | `config.toml` (settings), `trusted_devices.toml` (paired devices) |
| `%LOCALAPPDATA%\ios-screen-mirror\` | `identity.toml` (device identity; private key encrypted with DPAPI), `logs\`, `crash\` |

## License and Legal Notices

- This project is open source under **GPL-3.0-only**. See [`LICENSE`](LICENSE) for the full license text.
- The FairPlay handshake uses playfair code from [UxPlay](https://github.com/FDH2/UxPlay) (GPL-3.0); audio decoding uses [fdk-aac](https://github.com/mstorsjo/fdk-aac) (Fraunhofer FDK AAC license). Pinned sources for both are included in `third_party/`, and binary packages include their license texts. Rust dependency copyright and license notices are included in `LICENSES\rust-dependencies.txt` in binary packages. FDK AAC grants no patent license; evaluate patent authorization separately before distribution or use.
- AirPlay, iPhone, and iPad are trademarks of Apple Inc. This project is not affiliated with Apple and uses these names only to describe compatibility.

## Contribution

Contributions of code, documentation, and translations are welcome through [Pull Requests](https://github.com/OBG-tech/IOS-screen-mirror/pulls). Before submitting, read the development, testing, and contribution guidelines in [Agents.md](Agents.md) and ensure that the relevant checks pass.

---

If you like this project, please consider giving it a **Star**. If you find a problem, please open an [Issue](https://github.com/OBG-tech/IOS-screen-mirror/issues).
