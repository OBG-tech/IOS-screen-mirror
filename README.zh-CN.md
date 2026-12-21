# <center> IOS-Screen-Mirror

<p align="center">
  <img src="assets/icon.png" alt="ios-screen-mirror 图标" width="128">
</p>

<p align="center">
  <a href="README.md">English</a> | <strong>简体中文</strong>
</p>

在 Windows 电脑上接收 iPhone / iPad 的 **AirPlay 屏幕镜像**：打开 iOS「控制中心 → 屏幕镜像」，选择这台电脑，画面和声音就会投到 Windows 上。

主打 **低占用**：解码和缩放走显卡的专用视频单元，空闲时不占 CPU，尽量不影响电脑上同时运行的游戏、剪辑等程序。

> **当前版本：v0.0.2。** 已在 Windows 上验证视频和音频传输，延迟与画质可控，性能开销较低。

## 功能

- 被 iOS「屏幕镜像」自动发现（系统 mDNS，与 Apple Bonjour 共存）
- H.264 最高 1080p60；有 HEVC 硬解时支持 H.265 最高 4K60
- 镜像音频（AAC-ELD），音频输出可选「跟随系统默认」或指定设备，投屏中可热切换
- 首次连接的设备需输入屏幕上显示的 4 位 PIN，配对过的设备免输
- 可指定解码用的显卡（例如独显笔记本用核显解码）；没有硬解时自动改用 CPU 解码（1080p30）
- 系统托盘常驻 + 设置窗口，界面支持简体中文 / English

暂不支持：多台设备同时投屏、纯音频 AirPlay、视频 URL 投送、自动更新。

## 系统要求

| 项目 | 要求 |
| --- | --- |
| 接收端 | Windows 10 1809+ / Windows 11，x64，支持 DirectX 11 的显卡 |
| 发送端 | iOS / iPadOS 17 及以上 |
| H.265 / 4K | 显卡支持 HEVC 硬解，并安装 Microsoft Store 的「HEVC 视频扩展」 |
| 网络 | 电脑与 iOS 设备在同一局域网（同一网段） |

## 使用方法

### 直接使用 Release 中的安装包

1. 打开本项目的 [Releases 页面](https://github.com/OBG-tech/IOS-screen-mirror/releases)，下载最新版本的 `IOS-screen-mirror-<版本>-windows-x64-setup.exe`。
2. 运行安装程序并按提示完成安装。安装过程会请求管理员权限，用于写入 Program Files、创建快捷方式和配置防火墙。
3. 安装完成后启动 `ios-screen-mirror`，再按下面的步骤连接 iPhone 或 iPad。

如果不想安装，也可以下载 `IOS-screen-mirror-<版本>-windows-x64-portable.zip`，解压后直接运行其中的 `IOS-screen-mirror.exe`。

当前发布包尚未进行代码签名。如果 Windows SmartScreen 提示「Windows 已保护你的电脑」或「未知发布者」，请确认文件来自本项目的 Releases 页面，然后点击「更多信息」→「仍要运行」。

1. 运行 `IOS-screen-mirror.exe`，程序会常驻在系统托盘，并自动打开设置窗口。开机自启时只驻留托盘，不弹出设置窗口。
2. 首次运行时如果提示防火墙未放行，点击通知（或在设置「关于」页点「修复」），在 UAC 弹窗中确认。
3. 在 iPhone / iPad 上打开「控制中心 → 屏幕镜像」，选择电脑的名称（默认为计算机名）。
4. 如果电脑上弹出 PIN，在 iOS 上输入即可。

镜像窗口操作：

| 操作 | 效果 |
| --- | --- |
| 双击画面 / F11 | 切换全屏 |
| Esc | 退出全屏 |
| 右键 | 全屏、窗口置顶、断开投屏 |
| 关闭窗口 | 断开投屏 |

托盘右键菜单可以断开投屏、切换音频输出、设置窗口置顶、打开设置、开关开机自启。左键单击：投屏中把镜像窗口带到前台，否则打开设置。

### 搜不到设备或连不上？

- **曾经连接成功，后来突然找不到**：右键托盘图标选择「刷新设备发现」（设置「常规」页也有），无需改名或断开当前投屏。程序会先注销再重新注册 AirPlay 服务；修改设备名称也能触发同样的重新注册。
- **当前网络是「公用网络」**：Windows 默认只放行「专用网络」。推荐在 Windows 网络设置中把当前 Wi-Fi 改为「专用」；也可以在设置中选择「仍在公用网络使用」。
- **防火墙未放行**：托盘图标显示红色错误，按上面第 2 步放行。
- **电脑有多块网卡**（VPN、Hyper-V、WSL、VMware 虚拟网卡）：在设置「常规」页指定实际连接 Wi-Fi / 有线的网卡。
- 日志位于 `%LOCALAPPDATA%\ios-screen-mirror\logs\`，设置「关于」页可以直接打开。

## 软件架构

### 进程模型

```
IOS-screen-mirror.exe              主进程（常驻托盘）
├─ 主线程                          Win32 消息循环：托盘、PIN / 确认弹窗、镜像窗口
├─ ipc-server                      命名管道服务，供设置窗口和安装程序通信
├─ rtsp-listener / session-ctrl    AirPlay 控制连接（RTSP / HTTP）
├─ video-rx → video-decode → render     视频：解密 → Media Foundation 硬解 → D3D11 呈现
└─ audio-rx → audio-decode → audio-render   音频：解密 → AAC-ELD 解码 → WASAPI 输出

IOS-screen-mirror.exe --settings   设置窗口（egui 子进程，正常启动时自动打开、之后按需打开；
                                   关闭即退出，主进程退出或崩溃时随之关闭）
```

- 没有异步运行时，全部是阻塞 I/O + 专用线程，空闲时没有任何轮询。
- 视频路径零拷贝：解码后的帧一直留在显存里，由硬件视频处理器缩放后直接 Present。
- 设置窗口是独立进程，只通过命名管道读写配置；配置文件只由主进程写入。它只在连上主进程后才创建窗口，管道断开即退出，不会留下孤立窗口。

### 模块划分

项目是一个 Cargo workspace，按「协议 / 平台 / 界面」分层，依赖只从上往下，`app` 是唯一把各部分组装起来的地方：

```
app ─────────► settings-ui, win-media, win-platform, airplay, aac-eld, ism-common, i18n
settings-ui ─► ism-common, win-platform, i18n
win-media ───► ism-common
ism-common ──► i18n
airplay、aac-eld、win-platform、i18n：没有内部依赖
```

`airplay`、`aac-eld`、`ism-common`、`i18n` 与平台无关，可以在任何系统上编译和测试；`win-media`、`win-platform` 的实现只在 Windows 上编译。

| crate | 职责 |
| --- | --- |
| [`airplay`](crates/airplay) | AirPlay 协议核心：TXT 记录、RTSP 解析、`/info`、pair-setup / pair-verify、SRP PIN 配对、FairPlay、会话密钥、镜像与音频流、时钟同步。通过 `ReceiverDelegate` 回调和 `VideoSink` / `AudioSink` 接口与上层交互，不依赖任何 Windows API |
| [`aac-eld`](crates/aac-eld) | fdk-aac 的 AAC-ELD 解码封装 |
| [`common`](crates/common)（`ism-common`） | 配置、信任设备列表、运行状态、IPC 消息定义与编解码 |
| [`i18n`](crates/i18n) | 界面文案，编译期静态表，缺少任一语言即编译失败 |
| [`win-media`](crates/win-media) | 显卡枚举与解码 GPU 选择、Media Foundation 解码、D3D11 渲染、WASAPI 输出与热切换、DNS-SD 注册 |
| [`win-platform`](crates/win-platform) | 防火墙规则、注册表、命名管道、DPAPI、网络类别监听、单实例、防睡眠、崩溃转储 |
| [`settings-ui`](crates/settings-ui) | egui 设置窗口与 IPC 客户端 |
| [`app`](crates/app) | 可执行程序：托盘、镜像窗口、对话框、会话编排、IPC 服务、维护命令行 |

## 从源码构建

### 在 Windows 上构建

需要 Rust（stable）、Visual Studio Build Tools（MSVC + Windows SDK）和 Git。playfair 与 fdk-aac 的固定版本源码及许可证已随仓库提供在 `third_party\`，无需单独下载。

```powershell
cargo build --release
```

产物：`target\release\IOS-screen-mirror.exe`。C 运行库为静态链接，不依赖 VC++ 运行库。

### 在 macOS / Linux 上交叉编译

已在 macOS（Apple Silicon）上验证可以产出完整的 `IOS-screen-mirror.exe`（含 C 代码、版本信息和清单资源）。

```bash
brew install llvm                       # 提供 clang-cl、llvm-lib、llvm-rc
cargo install --locked cargo-xwin       # 首次构建时自动下载 MSVC CRT 与 Windows SDK
rustup target add x86_64-pc-windows-msvc
export PATH="$(brew --prefix llvm)/bin:$PATH"   # Homebrew 的 llvm 不会自动加入 PATH
cargo xwin build --release --target x86_64-pc-windows-msvc
```

链接使用 Rust 自带的 rust-lld，不需要另装 lld。链接时出现的 `LNK4099`（找不到 libcmt 的 pdb）警告可以忽略。

### 只做检查和测试

```bash
cargo test --workspace                                        # 平台无关部分的单元测试
cargo check --workspace --target x86_64-pc-windows-msvc       # Windows 代码的类型检查
```

在非 Windows 主机上做 Windows 检查时，C 代码的编译会被自动跳过，FairPlay 和 AAC 解码在运行时返回「不可用」，其余代码照常检查。也可以设置 `ISM_SKIP_NATIVE=1` 强制跳过。

## 命令行参数

| 参数 | 说明 |
| --- | --- |
| （无参数） | 正常启动：常驻托盘，并自动打开设置窗口 |
| `--tray` | 只驻留托盘，不打开设置窗口（开机自启使用） |
| `--settings` | 设置窗口子进程（内部使用） |
| `--firewall add [--public]` | 添加防火墙规则（需在管理员进程中运行） |
| `--firewall remove` | 删除防火墙规则（需在管理员进程中运行） |
| `--cleanup [--purge]` | 便携版「移除系统改动」；`--purge` 同时删除设置和配对信息 |

## 数据位置

| 位置 | 内容 |
| --- | --- |
| `%APPDATA%\ios-screen-mirror\` | `config.toml`（设置）、`trusted_devices.toml`（已配对设备） |
| `%LOCALAPPDATA%\ios-screen-mirror\` | `identity.toml`（本机设备身份，私钥经 DPAPI 加密）、`logs\`、`crash\` |

## 许可与声明

- 本项目以 **GPL-3.0-only** 开源，完整许可证见 [`LICENSE`](LICENSE)。
- FairPlay 握手使用来自 [UxPlay](https://github.com/FDH2/UxPlay) 的 playfair 代码（GPL-3.0）；音频解码使用 [fdk-aac](https://github.com/mstorsjo/fdk-aac)（Fraunhofer FDK AAC 许可）。两者的固定版本源码位于 `third_party/`，二进制包附带对应许可证文本；Rust 依赖的版权与许可清单位于二进制包的 `LICENSES\rust-dependencies.txt`。FDK AAC 不附带专利许可，分发与使用前需另行评估专利授权。
- AirPlay、iPhone、iPad 是 Apple Inc. 的商标，本项目与 Apple 无关，仅作兼容性描述。

## Contribution

欢迎通过 [Pull Request](https://github.com/OBG-tech/IOS-screen-mirror/pulls) 贡献代码、文档或翻译。提交前请阅读 [Agents.md](Agents.md) 中的开发、测试和提交规范，并确保相关检查通过。

---

如果喜欢本项目，可以给项目点一个 **Star**；如果发现问题，欢迎提交 [Issue](https://github.com/OBG-tech/IOS-screen-mirror/issues)。
