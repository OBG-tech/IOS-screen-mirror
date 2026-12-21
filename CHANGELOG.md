# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).
Contributor rules for this file are in [Agents.md §6.6](Agents.md#66-changelog-and-versioning).

## [Unreleased]

## [0.0.3] - 2026-12-21

### Added

- Added **Refresh discovery** to the tray menu and General settings. It withdraws and re-advertises the AirPlay services with the same name, waits for both registration results, and keeps the current mirroring session (§4.1, §8.1).

### Changed

- A full exit now closes the settings child process and withdraws AirPlay registrations. An immediate relaunch waits briefly for the old main process to finish before binding sockets and advertising again (§4.1, §8.2, §10).

## [0.0.2] - 2026-12-01

### Added

- Vendored the pinned playfair and fdk-aac source trees in `third_party/` so every tagged source checkout contains the complete corresponding source for its binaries (§11).
- Added monthly automated third-party update PRs with upstream tag/commit verification and a full CI run.
- Included the generated Rust dependency copyright and license notices as `LICENSES\rust-dependencies.txt` in installer and portable packages, with CI checks that keep them synchronized with `Cargo.lock` (§15.4).

### Changed

- Updated fdk-aac from v2.0.3 to v3.0.0.
- The project is now open source under GPL-3.0-only, including license metadata and executable/installer copyright notices (§11).
- Releases now attach only the Windows installer and portable ZIP; the custom source archive and `SHA256SUMS.txt` are no longer published (§15.1).
- Release and development package filenames, portable/source archive top-level directories, and the main executable now use `IOS-screen-mirror` with `IOS` capitalized; internal identifiers and data locations are unchanged (§15.1).

### Fixed

- Audio now recovers without reconnecting when iOS tears down and re-establishes only the audio stream while switching live streams. The receiver previously left the old audio sockets running and could not restart the audio pipeline (§4.3, §6).
- Mirroring no longer stops with a "session lost" notice when the sender changes resolution, for example when a video starts playing in the Bilibili app (stream switches from the screen size to 3840×2160). Frames left over from the old resolution were drawn with the new size and rejected by the GPU, and any such render error was treated as a lost GPU. Now only a real device removal or reset ends the session; other render errors drop the frame (§10).
- Turning the iPhone / iPad volume all the way down now silences the mirrored audio. The bottom of the iOS volume slider (-30 dB on the AirPlay scale) was played as a faint -30 dB instead of being muted, and a volume change sent before the audio stream started was ignored, so a session could start at full volume (§6.1).

## [0.0.1] - 2026-11-21

### Added

- Added the project icon and its idle (grey), warning (yellow badge) and error (red badge) variants as transparent PNGs, plus multi-resolution Windows ICOs for tray and menu use.
- Windows installer `ios-screen-mirror-<version>-windows-x64-setup.exe` (NSIS, zh-CN / en-US): machine-wide install to Program Files with one UAC prompt, optional autostart and desktop shortcut, Start menu shortcut, firewall rules, upgrade / repair / downgrade detection with rollback, and an uninstaller that can also delete the user's settings. Silent options `/S`, `/D=`, `/AUTOSTART=`, `/DESKTOPSHORTCUT=`, `/LAUNCH=`, `/LANG=`, `/ALLOWDOWNGRADE`, `/PURGE`; exit codes 0 / 1 / 2 / 3 / 4 / 3010 (§15.5–§15.9).
- Portable build `ios-screen-mirror-<version>-windows-x64-portable.zip` with the license texts and a bilingual README, and `SHA256SUMS.txt` for both files (§15.1, §15.10).
- Source archive `ios-screen-mirror-<version>-source.zip` with every release: the complete source including the pinned third-party sources (playfair, fdk-aac) that GitHub's automatic *Source code* archives lack, listed in `SHA256SUMS.txt` (§15.1).
- Release packages are published only from a `v<version>` tag and their installer writes no log. Development packages (`<version>-ci.<run>` / `<version>-local`) say "development build" in the installer and log setup and uninstall steps to `%TEMP%\ios-screen-mirror-setup.log` (§15.1.1).
- AirPlay screen-mirroring receiver for Windows 10 1809+ / Windows 11 x64 (v0.0.1 scope, see `docs/v0.0.1-design.md`): mDNS discovery, pair-setup / pair-verify / FairPlay handshake, H.264 and H.265 hardware decoding, AAC-ELD audio over WASAPI with hot device switching, on-screen PIN pairing, tray icon, egui settings window and zh-CN / en-US UI.

### Changed

- The tray icon, the mirror window, the settings window (title bar and taskbar) and `ios-screen-mirror.exe` in Explorer now show the product icon instead of the generic Windows application and information icons. The tray icon shows each state distinctly: grey when idle, colour while mirroring, a yellow exclamation badge for warnings and a red one for errors (§8.1).
- Starting the program now opens the settings window as well as the tray icon. Autostart at sign-in passes the new `--tray` flag and stays in the tray; an existing autostart entry is updated on the next start (§8.2).
- Building from source now requires Rust 1.95 or newer (`rust-version` in `Cargo.toml`). The locked dependencies already needed 1.88, so 1.80 could not build the project; the AES library (aes 0.9) needs 1.89 and the settings window's GUI library (eframe 0.37) needs 1.95.

### Fixed

- The settings window stayed open after the main program exited or crashed. It now closes with the main program, and a settings window is never shown when the main program is not running (§8.2).
- The firewall warning stayed on after the user clicked "Allow" in the Windows Firewall prompt. The rules Windows creates from that prompt (`TCP/UDP Query User{…}`) are now counted, and the status updates as soon as firewall rules or profiles change, without restarting (§4.2).
- The "public network" warning was shown on a Private network when an idle VPN or virtual adapter (for example Radmin VPN) was on a Public network. Only adapters that carry traffic are considered now. When a network adapter is chosen in settings, its own network category is used (§4.2).
- The PIN window flashed and closed at once when an iPhone started pairing, so the PIN could not be read. It now stays open until pairing succeeds, the device is locked out, or 60 s pass (§4.5).
- iOS showed "Unable to connect" after the correct PIN was entered. PIN pairing requests sent to `/pair-setup-pin`, including the 64-byte proof field iOS uses, are now accepted (§4.5).

[Unreleased]: https://github.com/OBG-tech/IOS-screen-mirror/compare/v0.0.3...HEAD
[0.0.3]: https://github.com/OBG-tech/IOS-screen-mirror/compare/v0.0.2...v0.0.3
[0.0.2]: https://github.com/OBG-tech/IOS-screen-mirror/compare/v0.0.1...v0.0.2
[0.0.1]: https://github.com/OBG-tech/IOS-screen-mirror/releases/tag/v0.0.1
