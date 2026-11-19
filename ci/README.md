# ci/

CI 脚本（CI-1 阶段，设计见 [`docs/ci-design.md`](../docs/ci-design.md)）。GitHub workflow 只是薄壳（[`.github/workflows/ci.yml`](../.github/workflows/ci.yml)），所有检查逻辑都在这里，本地可以直接运行同样的命令复现 CI。

## 文件

| 文件 | 作用 | 在哪运行 |
| --- | --- | --- |
| `lib.sh` / `common.ps1` | 共用函数（日志、失败、原生组件检查、读取 workspace 版本） | 被其他脚本引用 |
| `third-party.lock` | playfair / fdk-aac 的 tag 与 commit SHA | — |
| `third-party.sh [--offline]` | 校验上游 tag 仍指向锁定的 commit，按需运行 `scripts/fetch-third-party.sh`，再校验 `third_party/*/VERSION` | 全部 |
| `changes.sh <base>` | 判断是否需要编译：没有 `Cargo.toml` 或只改了文档（`docs/`、`*.md`、`LICENSE*`）时输出 `build=false` | CI `changes` job |
| `lint.sh [--no-fmt]` | `cargo fmt --check` + `cargo clippy --workspace --all-targets -- -D warnings` | Linux（可移植代码）、Windows（全部代码，`--no-fmt`） |
| `test.sh` | `cargo test --workspace`；先确认 FairPlay 与 fdk-aac **真的被编译了**，否则失败 | Linux、Windows |
| `msrv.sh` | 用 `Cargo.toml` 中的 `rust-version` 执行 `cargo check` | Linux |
| `build-release.ps1` | release 构建 + 原生组件检查，输出 exe 路径 | Windows |
| `pe-check.ps1 -Exe <exe>` | 静态检查：x64 GUI、无 VC++ 运行库导入、VERSIONINFO、清单 | Windows |
| `smoke.ps1 -Exe <exe>` | 启动冒烟测试（下表） | Windows |

### 原生组件检查

`airplay`、`aac-eld` 的 build.rs 在缺少 C 工具链或 `third_party/` 时会静默设置 `cfg(ism_no_fairplay)` / `cfg(ism_no_fdk)`，产物能编译却不能用。脚本用 `cargo --message-format=json` 输出中的 `build-script-executed` 消息检查这两个 cfg（缓存命中的构建也会输出），出现即失败。这替代了设计文档 §3 C1 的 `ISM_REQUIRE_NATIVE`，不需要改产品代码。

### 冒烟测试步骤（`smoke.ps1`）

| # | 内容 |
| --- | --- |
| S2 | 未知参数 → 退出码 2 |
| S3 | 托盘模式启动，15 s 内出现命名管道 |
| S4–S8 | IPC：`hello`、`get_config`、`list_gpus`、`list_audio_devices`（runner 无声卡，覆盖「没有音频设备」路径）、`get_status`（控制端口在 7000–7199；其余端口空闲时为 0） |
| S9 | 经 `127.0.0.1` 与 `::1` 发送 `GET /info`，校验 200、binary plist、关键字段、`pi` 与 `identity.toml` 一致 |
| S12 | 空闲 10 s 的 CPU 时间与工作集，超出预算只警告 |
| S11 | 第二次启动 10 s 内退出，第一个实例仍在运行 |
| S13 | IPC `shutdown` 后 5 s 内以 0 退出 |
| S10 | 占住 7000 后重新启动：控制端口后移、`/info` 正常、`pi` 不变 |
| S14 | `crash\` 为空，日志无 `ERROR` / panic。唯一例外（记为警告）：设置窗口因缺少 OpenGL 2.0+ 无法打开，见下文「已知限制」 |

S1（`--version`）待程序实现该参数后再加；版本号目前由 `pe-check.ps1` 从 VERSIONINFO 检查。数据目录通过 `APPDATA` / `LOCALAPPDATA` 隔离到临时目录，失败时日志（不含 `identity.toml`）作为 artifact 上传。

## 本地运行

在含产品代码的工作副本根目录（macOS / Linux / Windows Git Bash）：

```bash
bash ci/third-party.sh
bash ci/lint.sh
bash ci/test.sh
bash ci/msrv.sh
```

Windows（PowerShell 7）：

```powershell
./ci/build-release.ps1
./ci/pe-check.ps1 -Exe target/release/ios-screen-mirror.exe
./ci/smoke.ps1 -Exe target/release/ios-screen-mirror.exe
```

需要 `jq`（GitHub runner 自带）。

## 触发方式

- PR：加标签 `run-ci`（workflow 开始后自动移除，新推送后再加一次），或 Actions 页面「Run workflow」/ `gh workflow run ci.yml --ref <分支>`。
- 推送到 `main`：自动运行。
- 当前树没有 `Cargo.toml`（例如产品代码尚未合入 `main`）时，所有编译 job 自动跳过，`ci-ok` 通过。

## 仓库一次性设置（需要仓库管理员）

1. 创建标签：`gh label create run-ci --description "Run CI on this PR" --color 0E8A16`
2. `main` 分支保护：必需检查 `ci-ok`；**不**勾选「Require branches to be up to date before merging」。

## 接入状态

接收端代码合入 `main` 后，CI 接入时发现的问题已在 PR #3 中修复（2026-11-19）：

| 检查 | 处理 |
| --- | --- |
| `cargo fmt --check` | 全部代码按 rustfmt 格式化（单独的 `style:` 提交，无代码改动） |
| clippy `-D warnings` | 主机与 MSVC 目标的 21 处问题已修复，无行为改动；`app/src/win/audio.rs` 中 `Msg::Frame` 的 `large_enum_variant` 显式 `allow`：装箱会导致每个音频帧一次堆分配（AGENTS.md §3.1 第 5 条） |
| MSRV | `rust-version` 从 1.80 改为 1.88 |

在 macOS 上已通过：`lint.sh`、`test.sh`（原生组件已编译，54 个测试）、`msrv.sh`、MSVC 目标 `cargo check` 零警告；`cargo xwin` 交叉构建的 release exe 通过与 `pe-check.ps1` 相同规则的 PE 检查（Python 复刻）。整条 workflow（含 `build-release.ps1`、`pe-check.ps1`、`smoke.ps1`）已在 GitHub runner 上全部通过（run 44482671119，`ceea9e3`）；Windows 专属代码仍未在真实硬件上测试。

## 已知限制（首次 runner 运行发现）

- **设置窗口需要 OpenGL 2.0+**：GitHub Windows runner 没有 GPU 驱动，只有系统自带的 OpenGL 1.1，S11 打开的设置窗口会以「egui_glow requires opengl 2.0+」退出。没有 GPU 驱动的虚拟机与远程桌面会话同样如此，这是产品问题，修复前 S14 只把这一条记为警告。
- **空闲工作集**：S12 实测 19.8 MB，超出 15 MB 预算（只警告，M8 处理）。
