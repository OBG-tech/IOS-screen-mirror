# Agents.md

Guidance for AI coding agents and human contributors working on **ios-screen-mirror**. It describes what the product must do, how the code is organised, the rules every change must follow, and what remains to be built.

The authoritative specification is [`docs/v0.0.1-design.md`](docs/v0.0.1-design.md) (written in Chinese). This file summarises it in English and adds engineering conventions. **When they disagree, the design document wins.** Section numbers below (§n) refer to that document.

---

## 1. Project overview

ios-screen-mirror is an **AirPlay screen-mirroring receiver for Windows**. An iPhone or iPad on the same LAN opens *Control Center → Screen Mirroring*, picks the Windows PC, and its screen and audio appear on the PC.

| Item | Value |
| --- | --- |
| Target platform | Windows 10 1809+ / Windows 11, x64 |
| Senders | iOS / iPadOS 17+ (older may work, not tested) |
| Language | Rust (stable, edition 2021) plus vendored C/C++ (playfair, fdk-aac) |
| UI languages | Simplified Chinese (zh-CN), English (en-US) |
| Executable | `IOS-screen-mirror.exe` |
| Distribution | Open source under GPL-3.0-only (see §11 licensing) |

### 1.1 Core goals (in priority order)

1. **Discoverable** — appears in the iOS Screen Mirroring list.
2. **Audio + video mirroring** — complete, synchronised.
3. **Minimal resource usage** — must not noticeably slow down games, video editing, or compiles running at the same time. This is the primary engineering constraint.
4. **Hot-switchable audio output** — follow the system default or a chosen device, and switch during a session without dropping it.

### 1.2 Non-goals

- macOS-sender-only features (extended desktop, Sidecar).
- Recording, screenshots, touch back-channel / remote control.
- Cross-subnet or Internet mirroring.

---

## 2. Feature expectations

### 2.1 v0.0.1 scope

| Feature | Status in code | Spec |
| --- | --- | --- |
| mDNS advertisement of `_airplay._tcp` and `_raop._tcp` via `DnsServiceRegister`, automatic rename on name conflict | Implemented, untested on Windows | §4.1 |
| Dual-stack (IPv4 + IPv6) listening; ports auto-shift within 7000–7199 when taken | Implemented | §4.2 |
| Firewall rules (group `ios-screen-mirror`, program-scoped, LocalSubnet, Private profile; Public on explicit consent) | Implemented | §4.2 |
| Public-network detection and guidance | Implemented | §4.2 |
| `/info`, pair-setup, pair-verify, FairPlay (`fp-setup`), SETUP / RECORD / TEARDOWN, heartbeat | Implemented | §4.3 |
| Session key derivation, AES-CTR video, AES-CBC audio | Implemented, unit-tested | §4.4 |
| On-screen 4-digit PIN (SRP-6a), trusted-device list, lockout after 3 failures | Implemented | §4.5 |
| Single session; switch confirmation dialog (default *Reject*, 15 s timeout) | Implemented | §4.6 |
| H.264 up to 1080p60 via Media Foundation + DXVA | Implemented, untested | §5.2 |
| H.265 up to 4K60 when the GPU and HEVC Video Extensions allow it | Implemented, negotiation fields unverified | §5.3 |
| Decode-GPU selection (Auto / specific adapter, persisted by vendor+device+subsys IDs) | Implemented | §5.2.1 |
| CPU decode fallback (H.264, capped at 1080p30) | Implemented; WARP shader fallback **missing** | §5.2.2 |
| D3D11 video processor + flip-model swap chain on a dedicated render thread | Implemented | §5.4 |
| Mirror window: windowed, double-click / F11 fullscreen, Esc, context menu, close = disconnect, rotation-aware resize | Implemented | §5.4 |
| Prevent sleep / display-off during a session | Implemented | §5.4 |
| Audio: RTP, jitter buffer, resend requests, AAC-ELD decode, WASAPI event-driven output with MMCSS | Implemented | §6 |
| Audio device selection and hot switching, fallback when device unplugged | Implemented | §6.2, §6.3 |
| In-process volume (no system volume change), 20 ms gain ramp | Implemented | §6.1 |
| Clock sync, audio-master A/V sync, two latency modes, drift compensation | Implemented | §7 |
| Tray icon with idle / mirroring / warning / error states and menu | Implemented (placeholder icons) | §8.1 |
| egui settings window as a child process | Implemented | §8.2 |
| Balloon notifications, AppUserModelID | Implemented | §8.3 |
| zh-CN / en-US UI, follow-system default, live switching | Implemented | §8.4 |
| Named-pipe IPC with owner-only DACL | Implemented | §8.5 |
| Config / trusted devices / identity persistence with schema versioning | Implemented | §9 |
| Error handling: single instance, panic isolation, crash minidumps, autostart path repair | Implemented; GPU device-lost **ends** the session instead of recovering | §10 |
| NSIS installer (`setup.exe`), portable `.zip`, install tests, two-file draft-release workflow | Implemented (`installer/`, `ci/package.ps1`, `ci/install-test.ps1`, `release.yml`); compiles with `makensis /WX`, **not yet run on Windows** | §15 |

### 2.2 Later versions (out of scope for v0.0.1)

Multiple simultaneous senders · audio-only AirPlay (ALAC, Music app) · video URL casting (YouTube-style AirPlay video) · fixed-password mode · automatic updates · `.msi` package · ARM64 build · winget submission.

Do not implement these unless the design document is updated first.

---

## 3. Performance budget

Performance is an acceptance criterion, not a nice-to-have (§2). Reference machine: 10th-gen Core i5 / Ryzen 5 3600 class CPU, integrated or any DX11 discrete GPU, 5 GHz Wi-Fi.

| Scenario | Metric | Target |
| --- | --- | --- |
| Idle in tray | CPU | ≈ 0% (no polling, only blocking waits) |
| | Working set | ≤ 15 MB |
| 1080p60 H.264 | CPU / GPU 3D engine / memory | ≤ 3% / ≤ 3% / ≤ 80 MB |
| 4K60 H.265 | CPU / GPU 3D engine / memory | ≤ 5% / ≤ 5% / ≤ 150 MB |
| End-to-end latency (low-latency mode) | iOS screen → Windows screen | ≤ 150 ms |
| Audio device switch | Audible gap | ≤ 150 ms, session survives |
| Running alongside a 3D game | Game FPS drop | < 2% |

### 3.1 Design rules that follow from the budget

Every change must respect these (§2.1):

1. **Zero-copy video.** Network → decrypt → hardware decoder (NV12/P010 texture in VRAM) → `ID3D11VideoProcessor` → swap chain. Decoded frames are never read back to system memory (CPU-decode fallback is the only exception).
2. **Fixed-function units over shaders** for decode, scale and colour conversion.
3. **Event-driven, never spinning.** No fixed-rate render loop; Present only when a new frame arrives; skip Present when minimised/occluded but keep decoding. WASAPI runs in event mode.
4. **No async runtime.** Blocking sockets and dedicated threads; do not add tokio/async-std. Threads are stopped by shutting down their socket or poking them, never by polling a flag on a timer.
5. **No per-frame heap allocation** in the media paths; reuse pooled buffers.
6. **Hardware AES** via RustCrypto (`aes` uses AES-NI automatically).
7. **Let Windows resample** (`AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM`); no resampler in-process.
8. **Settings UI out of process.** The main process must never link egui state at runtime.

---

## 4. Architecture

### 4.1 Processes and threads

```
IOS-screen-mirror.exe            main process, lives in the tray
├─ main thread                   Win32 message loop: tray, PIN/confirm dialogs, mirror window messages
├─ ipc-accept / ipc-conn         named-pipe server
├─ rtsp-listener / session-ctrl  AirPlay control connections (one thread per connection)
├─ timing                        NTP-style clock sync (UDP)
├─ video-rx → video-decode → render
├─ audio-rx → audio-decode → audio-render (MMCSS "Audio")
└─ system callback threads       DNS-SD, IMMNotificationClient, INetworkEvents (post messages only)

IOS-screen-mirror.exe --settings settings child process (egui), started on demand
```

With no session, only the main thread, the IPC accept thread and the RTSP listener exist, and all of them block.

### 4.2 Crates

```
crates/
├─ airplay/       protocol core — platform independent, unit-tested on any OS
├─ aac-eld/       fdk-aac AAC-ELD decoder wrapper (C++ built with `cc`)
├─ common/        package `ism-common`: config, trusted devices, status, IPC protocol
├─ i18n/          compile-time string tables (zh + en required per key)
├─ win-media/     GPU enumeration/selection, MF decoder, D3D11 renderer, WASAPI, DNS-SD
├─ win-platform/  firewall, registry, named pipes, DPAPI, network list, single instance, power, crash dumps
├─ settings-ui/   egui settings window + IPC client
└─ app/           binary `IOS-screen-mirror`: orchestration, tray, windows, IPC server, CLI
installer/        NSIS script, zh-CN / en-US strings, plugins.lock (pinned NSIS + UAC plug-in)
scripts/          fetch-third-party.{sh,ps1}
docs/             design documents
third_party/      vendored C sources, pinned in ci/third-party.lock and updated monthly
```

Internal dependency graph (keep it acyclic and pointing downward):

```
app ─────────► settings-ui, win-media, win-platform, airplay, aac-eld, ism-common, i18n
settings-ui ─► ism-common, win-platform, i18n
win-media ───► ism-common
ism-common ──► i18n
airplay, aac-eld, win-platform, i18n: no internal dependencies
```

### 4.3 Key interfaces

- **`airplay::Receiver`** owns all protocol sockets and threads. `Receiver::start(ReceiverConfig, Arc<dyn ReceiverDelegate>)`, `update_config`, `disconnect`, `ports`, `stop`.
- **`airplay::ReceiverDelegate`** is how the protocol layer asks the application for decisions and hands over media: `is_trusted`, `show_pin`, `paired`, `admit` (→ `Admission::Accept | Busy`), `session_started` (→ `MediaSinks`), `session_ended`, `volume`.
- **`VideoSink` / `AudioSink`** receive Annex-B access units and AAC-ELD frames with local-clock timestamps. The protocol crate never sees a Windows type.
- **`app::win::events::UiEvent`** is the only way worker threads reach the main thread (channel + `PostMessageW(WM_APP_EVENT)`).
- **IPC** (`ism_common::ipc`): 4-byte little-endian length + UTF-8 JSON, ≤ 1 MiB per message, `hello` handshake with `PROTOCOL_VERSION`. Clients open two connections: one request/response and one `subscribe` connection that only receives `status_changed` pushes, because synchronous pipe handles serialise reads and writes.

### 4.4 Data locations (§9)

| Path | Contents |
| --- | --- |
| `%APPDATA%\ios-screen-mirror\` | `config.toml`, `trusted_devices.toml` (both carry `schema_version`) |
| `%LOCALAPPDATA%\ios-screen-mirror\` | `identity.toml` (device ID, `pi`, DPAPI-protected Ed25519 key — must never roam), `logs\` (5 MB × 3), `crash\` (3 minidumps) |

- Only the main process writes these files, atomically (temp file + rename).
- Older schema → migrate and back up as `*.v<N>.bak`. Newer schema (after a downgrade) → run with defaults and **never overwrite** the file.
- `identity.toml` stays compatible across all versions so iOS keeps recognising the PC.

---

## 5. Build, test and verify

### 5.1 Prerequisites

- Rust stable with the `x86_64-pc-windows-msvc` target.
- Third-party sources are vendored in `third_party/`; tags and commits are pinned in `ci/third-party.lock`. Use `scripts/fetch-third-party.sh` (macOS/Linux) or `scripts\fetch-third-party.ps1` (Windows) only to refresh them.
- Native Windows build: Visual Studio Build Tools (MSVC + Windows SDK).
- Cross-compiling from macOS/Linux (verified on macOS arm64): Homebrew LLVM on `PATH` (`clang-cl`, `llvm-lib`, `llvm-rc`) and `cargo-xwin`; linking uses the bundled rust-lld. `LNK4099` warnings about missing libcmt pdbs are harmless.

### 5.2 Commands

```bash
cargo test --workspace                                         # host unit tests
cargo check --workspace --all-targets --target x86_64-pc-windows-msvc
cargo build --release                                          # on Windows
cargo xwin build --release --target x86_64-pc-windows-msvc     # cross build (needs LLVM on PATH)
pwsh ci/package.ps1 -Exe target/release/IOS-screen-mirror.exe   # development package (0.0.1-local) in dist/
```

- There are two package kinds (design §15.1.1). **Development packages** (default; version `<ver>-ci.<run>` in CI, `<ver>-local` locally) have an installer that logs to `%TEMP%\ios-screen-mirror-setup.log` and says "development build". **Release packages** (`ci/package.ps1 -Release`) have exactly the workspace version and write no log; only `release.yml` builds them, and only a pushed `v*` tag publishes them. Installer diagnostics go through the `DEVLOG` macro only, never ad-hoc temporary code.
- Packaging downloads the NSIS version and UAC plug-in pinned in `installer/plugins.lock` (SHA-256 checked) into `.ci-tools/`. On macOS it uses Homebrew's `makensis` of the same version instead. `ci/install-test.ps1` really installs and uninstalls; run it only on a disposable Windows VM.

- When the C toolchain for the target is missing (e.g. `cargo check` for MSVC from macOS) or `ISM_SKIP_NATIVE` is set, build scripts skip the C build and set `cfg(ism_no_fairplay)` / `cfg(ism_no_fdk)`. The code then compiles and returns an *unavailable* error at runtime.
- `.cargo/config.toml` enables `+crt-static` for MSVC. The shipped exe must not depend on the VC++ runtime.

### 5.3 Definition of done for a change

1. `cargo test --workspace` passes on the host.
2. `cargo check --workspace --all-targets --target x86_64-pc-windows-msvc` passes with **zero warnings**.
3. New protocol logic in `airplay` comes with unit tests, ideally using captured real traffic as test vectors.
4. When `Cargo.lock` changes, regenerate `third_party/LICENSES/rust-dependencies.txt` with `bash ci/rust-licenses.sh` (cargo-about 0.9.3 with the `cli` feature). CI and release verification check that it is current.
5. Windows-only behaviour is tested on real hardware before it is called done. Say clearly in the PR when something was only type-checked.
6. If the change alters behaviour described in the design document, update the document in the same PR.
7. Every user-visible change has an entry under `## [Unreleased]` in [`CHANGELOG.md`](CHANGELOG.md), in the same commit or PR (see §6.6).

---

## 6. Coding conventions

### 6.1 Structure and decoupling

- Keep `airplay`, `aac-eld`, `ism-common` and `i18n` free of Windows APIs so they build and test everywhere.
- Windows-only modules are gated with `#[cfg(windows)]`. On other platforms `win-media` exposes only its portable modules (`pcm`, `select`), `win-platform` compiles empty, and `app` prints an "unsupported platform" message.
- New OS integrations belong in `win-platform` (system services) or `win-media` (graphics/audio/media). `app` only composes them.
- Communicate across threads with channels and `UiEvent`. Do not share Win32 handles or COM objects across threads unless the API is documented as free-threaded. Wrap such cases in `SendCom` / `SendHwnd` with a comment explaining why it is safe.

### 6.2 Rust style

- `rustfmt` defaults. Use `thiserror` for library errors and `anyhow` only in the binary.
- `unsafe` blocks must be minimal, and each FFI or COM call site must be obvious. Every `unsafe impl Send/Sync` needs a justification comment.
- No `unwrap()` / `expect()` on data that comes from the network or from files. Malformed input from iOS must end the session, not panic the process.
- A panic in a session thread must end only that session; the tray process keeps running.
- Logging uses `tracing`, in **English**, at `info` by default. Never log key material, PINs or private keys.

### 6.3 Internationalisation

- Every user-visible string lives in `crates/i18n/src/strings.rs` and must have both `zh` and `en`; the `strings!` macro rejects keys missing either.
- Placeholders are `{0}`, `{1}`, … and are filled with `Lang::fmt`.
- The advertised device name is user data and is never translated.

### 6.4 Security and privacy

- The IPC pipe is restricted to the current user's SID (explicit DACL, `PIPE_REJECT_REMOTE_CLIENTS`, `FILE_FLAG_FIRST_PIPE_INSTANCE`).
- The main program always runs as `asInvoker`. Elevation happens only in short-lived child processes (`--firewall add|remove`) started through UAC.
- Firewall rules are always scoped to this exe's path and `LocalSubnet`. Opening the Public profile requires explicit, confirmed user consent.
- The Ed25519 identity key is stored only DPAPI-protected and only in `%LOCALAPPDATA%`.

### 6.5 Git and PRs

- Branch from `main`, using names like `feat/…`, `fix/…`, `docs/…`.
- Use Conventional Commit messages (`feat:`, `fix:`, `docs:`, `refactor:`, `test:`, `chore:`).
- In PR descriptions, list what was verified on real Windows hardware and what was only compiled.
- **Merge PRs with *Squash and merge*** so each PR lands on `main` as a single commit. Do not use merge commits or *Rebase and merge*. The squashed commit title must be a Conventional Commit message (usually the PR title) followed by the PR number, e.g. `feat: add PIN lockout (#12)`.
- Commit vendored `third_party/` updates together with `ci/third-party.lock`, fetch-script defaults and a changelog entry. Never commit `target/`.

### 6.6 Changelog and versioning

`CHANGELOG.md` follows [Keep a Changelog 1.1.0](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning 2.0.0](https://semver.org/spec/v2.0.0.html).

- **Every change a user, packager or upgrader could notice gets an entry** under `## [Unreleased]`, written in the same commit or PR as the code. That covers features, bug fixes, behaviour or UI text changes, config or data-format changes, new requirements (OS, drivers, runtimes) and security fixes. Pure refactors, test-only, CI-only and comment-only changes need no entry.
- Group entries under these headings, in this order, and only include the ones that have entries: `Added`, `Changed`, `Deprecated`, `Removed`, `Fixed`, `Security`.
- Write each entry as one line in **English** (like code and logs), past tense, from the user's point of view: say what changed and the visible symptom, not the function name. Reference the design-doc section (`§4.5`) when the change touches specified behaviour, and the PR or issue when one exists.
- Mark breaking changes with a leading **`BREAKING:`** and say what the user has to do (for example, a config `schema_version` bump, a removed CLI flag, or a changed data location).
- Never edit the entries of a released version. Correct mistakes with a new entry under `[Unreleased]`.
- **Releasing:** rename `[Unreleased]` to `## [x.y.z] - YYYY-MM-DD` (ISO date), add a fresh empty `[Unreleased]` above it, update the comparison links at the bottom, bump `version` in the workspace `Cargo.toml` to match (and refresh `Cargo.lock`). Land this release commit on `main` through a squash-merged PR, then push the tag `vx.y.z` on the resulting `main` commit — **the tag is the only way a release package is published** (design §15.1.1). It starts `release.yml`, which checks all of the above, builds a release package and creates a draft GitHub release; a maintainer publishes it after the manual checklist in its body. Release notes for the installer and the GitHub release are copied from that section.
- Before 1.0.0, a minor bump (`0.x.0`) may contain breaking changes; patch bumps (`0.0.x` / `0.x.y`) must not.

---

## 7. Behaviour reference

Use these details to resolve ambiguity when implementing or reviewing.

- **Admission (§4.6).** A reconnect from the same device (same pairing ID / public key) silently replaces the session. Another device must first pass PIN pairing if required, then gets a confirmation dialog. Only one confirmation is shown at a time; extra requests get *busy*. A timeout counts as reject.
- **PIN (§4.5).** 4 random digits, window times out after 60 s, 3 wrong attempts lock that device out for 60 s. With PIN disabled, any device may connect, and the trusted list is kept but not consulted.
- **Ports (§4.2).** Defaults are control 7000, event 7001, timing 7002, audio data 7003, audio control 7004, video 7100. On conflict, search upward within 7000–7199. Real ports reach iOS through mDNS SRV and SETUP responses.
- **Decode GPU (§5.2.1).** *Auto* picks a capable adapter that drives the mirror window's monitor, otherwise the strongest adapter with reduced negotiation. A missing chosen adapter falls back to Auto temporarily without changing the saved choice. Changes take effect on the **next** session.
- **Video errors (§10).** Drop frames until the next IDR. Rebuild the decoder after repeated failures.
- **Audio device events (§6.3).** Follow the default device when set to *follow system*. If a chosen device is unplugged, fall back to the default and switch back automatically when it returns. With no device at all, drop audio and keep video.
- **Latency modes (§7).** *Low latency* (default) presents immediately, with ~40 ms jitter target and ~20 ms output buffer. *Sync first* is audio-master: video waits for its audio time, and when more than 2 frames behind, jumps to the newest frame.
- **Drift compensation (§7).** Every 500 ms, compare ring-buffer fill with the target. Beyond ±5 ms, insert or drop one interpolated sample per 480-sample frame.
- **Closing the mirror window disconnects** the session (§12 #3).
- **Second launch** activates the running instance (opens settings) and exits (§10).
- **Autostart** writes `HKCU\…\Run\ios-screen-mirror` as `"<exe>" --tray`. If enabled, its path is repaired on every start (§10).
- **Settings window follows the main process (§8.2).** A normal launch opens it; `--tray` (autostart) does not. It only opens when the IPC pipe connects and closes when the pipe breaks.
- **Install kind (§15.10).** The program is *Installed* when its exe directory equals `HKLM\Software\ios-screen-mirror\InstallDir`, otherwise *Portable*.

---

## 8. Open verification items (§16)

These values come from open-source implementations (UxPlay / RPiPlay). Each must be confirmed with packet captures or real devices, then recorded in the design document. They are marked in the code with comments referencing §16.

| # | Item | Where in code |
| --- | --- | --- |
| 1 | `features` / `flags` TXT values and the PIN-required flag bit | `airplay/src/discovery_txt.rs` |
| 2 | `DnsServiceRegister` TXT, dual-stack and name-conflict status (assumed `9017`) | `win-media/src/dnssd.rs`, `app/src/win/mdns.rs` |
| 3 | Session key derivation details | `airplay/src/crypto.rs` |
| 4 | SRP group/hash, session-key (K) variant, pairing-ID location, PIN-required 470 flow. **Partly confirmed** on a real iPhone: `/pair-pin-start`, then a new connection with `/pair-setup-pin`, SHA-1 + RFC 5054 padding, 64-byte proof field (see design doc §16 #4) | `airplay/src/pairing/`, `receiver.rs` |
| 5 | Whether `eventPort` must be served | `airplay/src/receiver.rs` |
| 6 | HEVC negotiation fields and parameter-set format | `airplay/src/info.rs`, `mirror_stream.rs` |
| 7 | Whether iOS can be asked for a key frame (affects device-lost recovery and live GPU switching) | — |
| 8 | Whether WARP supports `ID3D11VideoProcessor` (else a pixel-shader path is needed) | `win-media/src/renderer.rs` |
| 9 | AAC-ELD AudioSpecificConfig `F8 E8 50 00` | `aac-eld/src/lib.rs` |
| 10 | Whether `RATEADJUST` works together with `AUTOCONVERTPCM` | `win-media/src/audio_out.rs` |
| 11 | Real 3D-engine cost of the video processor on Intel / NVIDIA / AMD | — |

---

## 9. Known gaps and next steps

The v0.0.1 milestones are M0–M9 (§13). The code covers M0–M7 at compile level. Remaining work, roughly in order:

1. **Run on Windows** and fix whatever the first real sessions reveal, starting with discovery, handshake and the first decoded frame (M1–M2).
2. **Resolve the §16 verification items** above and update the design document.
3. **GPU device-lost recovery.** Recreate the device, decoder and swap chain, wait up to 5 s for a key frame, then end the session (§10). Currently the session simply ends.
4. **WARP pixel-shader fallback** for NV12→RGB when the video processor is unavailable (§5.2.2).
5. **Bind sockets to the chosen interface** when a NIC is selected (§4.1). Currently only mDNS is restricted to it.
6. **Re-probe GPUs** on `WM_DISPLAYCHANGE` and driver updates (§5.2.1).
7. **Real tray and application icons**, replacing the system placeholders (§8.1).
8. **Performance measurement** against §3 with PresentMon / WPR, then optimisation (M8).
9. **Installer and release (M9, §15)**: the NSIS installer, portable zip, `SHA256SUMS.txt`, install tests and the draft-release workflow exist (`installer/`, `ci/package.ps1`, `ci/install-test.ps1`, `.github/workflows/release.yml`). Remaining: run the install tests on a runner and fix what they find, then the manual installer matrix of §14 (interactive UI, UAC with another admin account, multi-user, 3010, ARM64, Windows 10 1809).
10. **CI**: CI-1 (lint, host tests, Windows build + PE check + smoke test) is in `.github/workflows/ci.yml` and `ci/` (see `docs/ci-design.md`, `ci/README.md`); it passes on GitHub's Linux and Windows runners, but Windows-only code has still not been tested on real hardware. PR CI runs automatically on every open, reopen and new commit. CI-2 (packaging, install tests, `release.yml` drafting a GitHub release from a `v*` tag) is implemented but has not run on a runner yet; rehearse with `gh workflow run release.yml --ref <branch>` (dry run).

---

## 10. Licensing notes

- The project is open source under **GPL-3.0-only**; playfair (FairPlay) is **GPL-3.0**. Keep the complete corresponding source, including `third_party/`, available with every binary release.
- fdk-aac uses the Fraunhofer FDK AAC license. It grants no patent license; review patent implications before distribution.
- Ship both license texts in `LICENSES\` with any build (§15.4).
- "AirPlay", "iPhone" and "iPad" are Apple trademarks. Use them only to describe compatibility, and never use Apple logos.
