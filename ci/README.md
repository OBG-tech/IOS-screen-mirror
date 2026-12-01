# ci/

CI 脚本（CI-1 与 CI-2，设计见 [`docs/ci-design.md`](../docs/ci-design.md)）。GitHub workflow 只是薄壳（[`ci.yml`](../.github/workflows/ci.yml)、[`_package.yml`](../.github/workflows/_package.yml)、[`release.yml`](../.github/workflows/release.yml)），所有检查逻辑都在这里，本地可以直接运行同样的命令复现 CI。

## 文件

| 文件 | 作用 | 在哪运行 |
| --- | --- | --- |
| `lib.sh` / `common.ps1` | 共用函数（日志、失败、原生组件检查、读取 workspace 版本） | 被其他脚本引用 |
| `third-party.lock` | playfair / fdk-aac 的 tag 与 commit SHA | — |
| `third-party.sh [--offline]` | 校验上游 tag 仍指向锁定的 commit，按需运行 `scripts/fetch-third-party.sh`，再校验 `third_party/*/VERSION` | 全部 |
| `rust-licenses.sh [--check]` | 用 cargo-about 0.9.3 为 Windows 目标生成 `LICENSES/rust-dependencies.txt`；`--check` 只校验清单是否最新 | Linux、macOS；CI lint 与 release verify |
| `update-third-party.sh [--check]` | 检测 playfair / fdk-aac 最新稳定 tag，更新 vendored 源码、版本锁、获取脚本默认值和 CHANGELOG；`--check` 只检测不修改 | 每月更新 workflow、本地手动更新 |
| `changes.sh <base>` | 判断是否需要编译：没有 `Cargo.toml` 或只改了文档（`docs/`、`*.md`、`LICENSE*`）时输出 `build=false` | CI `changes` job |
| `lint.sh [--no-fmt]` | `cargo fmt --check` + `cargo clippy --workspace --all-targets -- -D warnings` | Linux（可移植代码）、Windows（全部代码，`--no-fmt`） |
| `test.sh` | `cargo test --workspace`；先确认 FairPlay 与 fdk-aac **真的被编译了**，否则失败 | Linux、Windows |
| `msrv.sh` | 用 `Cargo.toml` 中的 `rust-version` 执行 `cargo check` | Linux |
| `build-release.ps1` | release 构建 + 原生组件检查，输出 exe 路径 | Windows |
| `pe-check.ps1 -Exe <exe>` | 静态检查：x64 GUI、无 VC++ 运行库导入、VERSIONINFO、清单 | Windows |
| `smoke.ps1 -Exe <exe> [-ExpectInstallKind installed\|portable]` | 启动冒烟测试（下表） | Windows |
| `nsis.ps1` | 被 `package.ps1` 引用：下载并按 SHA-256 校验 `installer/plugins.lock` 中的 NSIS 与 UAC 插件，解压到 `.ci-tools/` | Windows；macOS / Linux 用 PATH 中同版本的 `makensis` |
| `package.ps1 -Exe <exe> [-PreRelease ci.N]` / `-Release [-Tag vX.Y.Z] [-Source <源码包>]` | 版本一致性检查，生成 `dist/` 下的安装包、便携版 zip、`SHA256SUMS.txt`（带 `-Source` 时也列入源码包）。默认开发包（安装程序写日志），`-Release` 为发布包（设计 §15.1.1） | Windows、macOS（需 `brew install makensis` 与 pwsh） |
| `install-test.ps1 -Setup <exe> -Zip <zip> -Version <ver>` | 安装测试 I1–I11（真实安装、卸载并删除用户数据，只在一次性机器上运行） | Windows runner |
| `source-archive.sh <ver> <目录>` | 手动生成源码包 `IOS-screen-mirror-<ver>-source.zip`：`git archive HEAD` + 钉住版本的 `third_party/`，可重复生成；不作为 Release 附件 | Linux |
| `release-verify.sh` | 发布前检查：tag 与版本、`Cargo.lock`、tag 在 main 上、CHANGELOG 有该版本一节 | Linux |
| `release-notes.sh <tag> <ver>` | 草稿 Release 正文 | Linux |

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
bash ci/rust-licenses.sh --check
bash ci/lint.sh
bash ci/test.sh
bash ci/msrv.sh
```

Windows（PowerShell 7）：

```powershell
./ci/build-release.ps1
./ci/pe-check.ps1 -Exe target/release/IOS-screen-mirror.exe
./ci/smoke.ps1 -Exe target/release/IOS-screen-mirror.exe
```

需要 `jq`（GitHub runner 自带）。Rust 许可证生成/校验另需精确版本的 cargo-about：

```bash
cargo install cargo-about --version =0.9.3 --locked --features cli
```

修改 `Cargo.lock` 后运行 `bash ci/rust-licenses.sh` 更新清单；不要手工编辑生成文件。

## 打包与发布（CI-2）

两类包见设计文档 §15.1.1：**开发包**（版本带 `-ci.N` / `-local`，安装与卸载程序写 `%TEMP%\ios-screen-mirror-setup.log`，界面标注 development build）与**发布包**（版本即 workspace 版本，不写日志，只能经 tag 发布）。

- 所有包文件都以 `archive: false` 逐个上传为 artifact，名称即文件名，下载得到的就是 `.exe` / `.zip` 本身，不会再套一层 zip。
- **打包**（`_package.yml`，开发包）：`main` 上每次推送都运行；PR 上仅当 `changes.sh` 判断改动涉及打包输入时运行。版本号为 `<workspace 版本>-ci.<run_number>`，产物保留 14 天，从不进入 Release。
- **发布**（发布包，只经 tag）：按 AGENTS.md §6.6 完成发布提交（CHANGELOG 改名为 `## [x.y.z] - 日期` 并更新底部对比链接、`Cargo.toml` 与 `Cargo.lock` 版本），squash 合入 `main` 后，在 `main` 上的该提交推送 tag `vx.y.z`。`release.yml` 重新从干净状态构建、打包（`-Release`）、跑安装测试，再创建 **草稿** Release，附件只有安装包和便携版两个文件；维护者完成正文中的人工测试清单后手动 Publish。
- **演练**：`gh workflow run release.yml --ref <分支>`（默认 `dry_run`），执行全部步骤但不创建 Release，两个文件作为 artifact 保留 30 天。

本地打包（macOS）：

```bash
brew install makensis
pwsh ci/package.ps1 -Exe <交叉编译得到的 exe> -PreRelease local
```

## 触发方式

- 第三方更新：`third-party-update.yml` 每月 1 日检测最新稳定 tag；有更新时创建独立分支和 PR，并显式触发该分支的完整 CI，不自动合并。也可在 Actions 页面手动运行。
- PR：创建、重新打开和每次推送新提交时自动运行；同一 PR 的新运行会取消旧运行。也可通过 Actions 页面「Run workflow」/ `gh workflow run ci.yml --ref <分支>` 手动运行。
- 推送到 `main`：自动运行。
- 当前树没有 `Cargo.toml`（例如产品代码尚未合入 `main`）时，所有编译 job 自动跳过，`ci-ok` 通过。

## 仓库一次性设置（需要仓库管理员）

1. `main` 分支保护：必需检查 `ci-ok`；**不**勾选「Require branches to be up to date before merging」。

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
