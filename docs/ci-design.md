# ios-screen-mirror CI 设计文档

| 项目 | 内容 |
| --- | --- |
| 适用版本 | v0.0.1 起 |
| 状态 | CI-1 已实现并在 runner 上通过；CI-2 已实现（`installer/`、`ci/package.ps1`、`ci/install-test.ps1`、`_package.yml`、`release.yml`），**尚未在 runner 上运行**。待确认项见本文 §11 |
| 日期 | 2026-11-18 |
| CI 平台 | GitHub Actions（仓库 `OBG-tech/IOS-screen-mirror`，公开，GPL-3.0-only） |
| 关联文档 | [`v0.0.1-design.md`](v0.0.1-design.md)（下文 §n 均指该文档章节，本文自身章节写作「本文 §n」） |

**修订记录**

| 日期 | 修订内容 |
| --- | --- |
| 2026-11-18 | 初稿：PR 冒烟测试、安装包构建与安装测试、发布流程 |
| 2026-11-18 | PR 上的 CI 改为手动触发（标签 `run-ci` / `workflow_dispatch`）；按实测重写分钟数估算 |
| 2026-11-19 | 记录 CI 接入时对接收端代码的修复（fmt、clippy、MSRV 1.88） |
| 2026-11-19 | 按 CI-1 实现同步：检查逻辑改为 `ci/` 下的 bash / PowerShell 脚本（不再使用 `xtask` crate）；C1、C3 改为不修改产品代码的实现方式，C2 延后；记录实测 MSRV 为 1.88 与接收端代码的待修复项 |
| 2026-11-20 | 按 CI-2 实现同步：NSIS 3.13 + UAC 插件 0.2.4c 钉在 `installer/plugins.lock`；「下一版本」安装包的版本规则；卸载测试从副本运行以取得退出码；`release.yml` 的 verify 增加 CHANGELOG 检查；新增退出码 4 |
| 2026-11-20 | 区分发布包与开发包（§15.1.1）：`ci/package.ps1 -Release`、`_package.yml` 的 `release` 输入；开发包写安装日志，发布包不写，去掉临时调试代码；workspace 版本带预发布标识时也能打包；verify 检查 CHANGELOG 日期与对比链接；`release` job 重跑时更新已有草稿 |
| 2026-11-21 | 发布文件增加源码包（`ci/source-archive.sh`，`release.yml` 的 `source` job，`package.ps1 -Source`）；所有发布文件以 `archive: false` 逐个上传为 artifact，不再套 zip；打包成功后删除中间 exe artifact（`cleanup` job） |
| 2026-12-01 | Release 与 workflow 附件精简为安装包和便携版；移除 `source` job 及源码包、校验文件上传；重跑已有草稿时清理旧附件 |
| 2026-12-01 | 项目改为 GPL-3.0-only 公开仓库；third_party 纳入 Git 并移除其缓存；新增每月依赖更新 PR 与显式 CI 触发 |
| 2026-12-01 | §4.1：所有 PR 的创建、重新打开和新提交自动运行 CI，移除 `run-ci` 标签与 `unlabel` job |

---

## 1. 目标与范围

### 1.1 目标

1. **每个 PR 在合并前守住 Agents.md §5.3 的「完成定义」**（PR 创建与更新时自动触发，见本文 §4.1）：主机单元测试通过；MSVC 目标零警告；并且比本地多做一步——在真实 Windows 上把 exe **构建出来并跑起来**（冒烟测试）。
2. **防止「看起来能编译、实际不能用」的产物**：构建脚本在缺少 C 工具链时会静默跳过 FairPlay / fdk-aac（`cfg(ism_no_fairplay)` / `cfg(ism_no_fdk)`）。CI 与发布构建必须强制编译原生代码，跳过即失败。
3. **安装包可重复构建**：同一个 tag 只经由 CI 产出 §15.1 规定的两个发布文件，安装包与便携版都经过自动安装 / 升级 / 卸载测试。
4. **成本可控**：能在 Linux 上做的检查不放到 Windows 上做，控制 runner 耗时与并发。

### 1.2 CI 能做与不能做的

| 能自动化（本文覆盖） | 不能在托管 runner 上自动化（仍按 §14 人工 / 实机执行） |
| --- | --- |
| 编译、lint、单元测试 | iPhone / iPad 真机投屏（发现、握手、出画面、出声音） |
| exe 静态检查（导入表、版本资源、清单） | GPU 硬解、视频处理器、多显卡选择（runner 只有 Microsoft Basic Render Driver / WARP） |
| 启动 → IPC → `/info` 握手前半段 → 退出的冒烟流程 | 音频输出、设备热切换（runner 没有音频设备） |
| 空闲 CPU / 内存的粗略采样 | §2 性能指标的正式测量（runner 性能波动大） |
| 静默安装、修复、升级、降级、卸载及系统改动核对 | 安装界面交互、UAC 输入其他管理员账号、多用户、Windows 10 1809（托管 runner 只有 Server 2022 / 2025） |

真机与性能测试留待本文 §10 的自托管硬件 runner 阶段。

---

## 2. 总体结构

```
.github/
├─ workflows/
│  ├─ ci.yml          PR / push main：lint、主机测试、Windows 构建 + 冒烟，以及（条件触发的）打包 + 安装测试
│  ├─ release.yml     推送 tag v*（或手动 dry-run）：构建 → 打包 → 安装测试 → 草稿 Release
│  └─ _package.yml    可复用 workflow：打包 + 安装测试，供 ci.yml 与 release.yml 共用
├─ actions/
│  └─ setup/          复合 action：工具链、third_party 获取与缓存、Rust 缓存
└─ dependabot.yml     GitHub Actions 与 Cargo 依赖每周更新
ci/                   检查 / 构建 / 冒烟（以及 CI-2 的打包、安装测试）脚本：bash + PowerShell，CI 和本地共用
installer/            NSIS 脚本、语言文件、钉住版本的 UAC 插件
rust-toolchain.toml   钉住 Rust 版本（本文 §11 Q3）
```

**原则：workflow 只是一层薄壳。** 所有实际逻辑放在 `ci/` 的脚本里，开发者在本地运行同一个脚本就能复现 CI 结果；YAML 只负责调度、缓存和上传产物。脚本清单与用法见 [`ci/README.md`](../ci/README.md)。

| 脚本 | 作用 | 阶段 |
| --- | --- | --- |
| `ci/third-party.sh` + `ci/third-party.lock` | 校验上游 tag 仍指向锁定的 commit，按需获取 third_party 并校验版本 | CI-1 |
| `ci/changes.sh` | 判断是否需要编译（无 `Cargo.toml` 或只改文档时跳过） | CI-1 |
| `ci/lint.sh` | `fmt --check` + clippy `-D warnings` | CI-1 |
| `ci/test.sh` | 单元测试，并确认原生组件被编译（本文 §3 C1） | CI-1 |
| `ci/msrv.sh` | 以 `rust-version` 执行 `cargo check` | CI-1 |
| `ci/build-release.ps1` | release 构建 + 原生组件检查 | CI-1 |
| `ci/pe-check.ps1` | exe 静态检查（本文 §5.1） | CI-1 |
| `ci/smoke.ps1` | 启动冒烟测试（本文 §5.2） | CI-1 |
| `ci/package.ps1` | 生成便携版 zip、安装包、`SHA256SUMS.txt`（本文 §6） | CI-2 |
| `ci/install-test.ps1` | 安装测试（本文 §7） | CI-2 |
| `ci/nsis.ps1` | 下载并校验 `installer/plugins.lock` 中钉住的 NSIS 与 UAC 插件（被 `package.ps1` 引用） | CI-2 |
| `ci/release-verify.sh` | 发布前检查（本文 §8.2 `verify`） | CI-2 |
| `ci/release-notes.sh` | 生成草稿 Release 正文（本文 §8.2 `release`） | CI-2 |

选择脚本而不是 Rust `xtask` crate：不给 workspace 增加只为 CI 存在的成员和依赖；Windows 侧需要的能力（PE 解析、命名管道、进程与网络操作）在 PowerShell 7 中都能直接调用 .NET 完成。bash 脚本兼容 macOS 自带的 bash 3.2、Linux 与 Windows 的 Git Bash；PowerShell 脚本需要 PowerShell 7（GitHub Windows runner 自带）。JSON 解析使用 `jq`（runner 自带）。

---

## 3. 需要的代码改动（CI 的前置条件）

设计初稿列出了以下前置改动。CI-1 实现时优先选择 **不修改产品代码** 的方式，使 CI 可以先于接收端代码合入 `main`：

| # | 改动 | 原因 | 实现状态 |
| --- | --- | --- | --- |
| C1 | 确保 CI 与发布产物包含 FairPlay 与 fdk-aac，原生构建被跳过即失败 | 防止产出没有 FairPlay / 没有音频解码的 exe | **已实现，未改 build.rs**：`ci/test.sh`、`ci/build-release.ps1` 用 `--message-format=json` 输出中的 `build-script-executed` 消息检查 `airplay`、`aac-eld` 的 cfg，出现 `ism_no_*` 即失败（缓存命中的构建同样输出该消息）。原方案（`ISM_REQUIRE_NATIVE` 环境变量让 build.rs `panic!`）不再需要 |
| C2 | 主程序新增 `--version`：输出 `ios-screen-mirror <版本> (<git 短 SHA>)` 并以 0 退出 | 冒烟测试确认版本；方便用户报问题。release 构建是 GUI 子系统，只在标准输出被重定向时才看得到输出 | **未实现**（需改产品代码与 §15.9）。在此之前版本号由 `ci/pe-check.ps1` 从 VERSIONINFO 检查，冒烟测试跳过 S1 |
| C3 | 第三方源码除 tag 外再钉住 **commit SHA** | tag 可以被移动；发布产物必须可追溯 | **已实现，未改 fetch 脚本**：`ci/third-party.lock` 记录 tag 与 commit，`ci/third-party.sh` 先用 `git ls-remote` 校验 tag 仍指向该 commit，再调用 `scripts/fetch-third-party.sh`。升级版本时两处同时修改 |
| C4 | `fetch-third-party` 同时整理许可证到 `third_party/LICENSES/`（`playfair-GPL-3.0.txt`、`fdk-aac-NOTICE.txt`） | §15.4 要求随附 `LICENSES\`；打包时直接复制 | **已实现**：两个 fetch 脚本生成该目录；`ci/third-party.sh` 在缺少许可证文本时重新获取 |
| C5 | 主进程的「数据目录」完全由 `APPDATA` / `LOCALAPPDATA` 决定（现状已如此，`Paths::from_env`），冒烟测试把它们指向临时目录，**不得**再读其他位置 | 冒烟测试互不污染、可并行 | 现状已满足 |
| C6 | 托盘图标创建失败（例如 runner 会话中 Explorer 未就绪）时只记日志、按 `Shell_NotifyIcon` 重试策略处理，**不能**让主进程退出 | 否则冒烟测试在无托盘环境下无法进行；真实环境里 Explorer 重启时同样需要这个行为 | 现状已满足（`Tray::new` 不会失败，添加图标失败不影响主进程），待 runner 实测确认 |
| C7 | 新增 `installer/` 下的 NSIS 脚本（M9 交付物，本文 §6.2 只规定它与 CI 的接口） | 安装包构建 | **已实现**：`installer/ios-screen-mirror.nsi`、`installer/include/`（SemVer 比较、经 IPC 关闭程序、带 AppUserModelID 的快捷方式）、`installer/lang/`（zh-CN / en-US）、便携版 `README.txt` 模板；本地用 Homebrew `makensis` 3.13 以 `/WX` 编译通过，未在 Windows 上运行 |
| C8 | 随二进制附带完整 Rust 依赖版权与许可清单 | 满足静态链接 Rust crates 的第三方许可再分发要求 | **已实现**：`ci/rust-licenses.sh` 使用 cargo-about 0.9.3 和 `ci/rust-licenses.hbs` 生成 `third_party/LICENSES/rust-dependencies.txt`；CI lint 与 release verify 用 `--check` 验证清单与 `Cargo.lock` 同步，安装版和便携版均附带该文件 |

---

## 4. `ci.yml`：PR 与 main 分支

### 4.1 触发与并发

**每个 PR 都自动运行 CI**：创建、重新打开和每次推送新提交分别触发 `opened`、`reopened`、`synchronize` 事件；合并前必须通过最新提交上的 `ci-ok`。

| 触发方式 | 事件 | 用途 |
| --- | --- | --- |
| 创建或重新打开 PR、向 PR 推送提交 | `pull_request`（默认 `opened` / `reopened` / `synchronize`） | **自动**。每次修改都在 PR 的合并结果上运行，旧任务由并发组取消 |
| Actions 页面「Run workflow」或 `gh workflow run ci.yml --ref <分支>` | `workflow_dispatch` | 备用；也用于没有 PR 的分支和月度第三方更新 PR |
| 推送到 `main` | `push` | **自动**。每次合并后跑一次：发现合并后才出现的冲突、构建 `package`、刷新 `main` 上的缓存（本文 §9.1） |

- **合并门禁**：分支保护把 `ci-ok` 设为必需检查。检查结果挂在提交 SHA 上，PR 推送新提交后自动产生新的检查，保证最后合并的就是测过的提交。
- `pull_request` checkout 的是 GitHub 生成的合并提交（PR 分支合并到当前 `main` 的结果），`workflow_dispatch` checkout 的是分支本身；第三方更新 workflow 因 `GITHUB_TOKEN` 创建的事件不会启动新 workflow，仍显式调用 `workflow_dispatch`。
- 分支保护**不**开启「Require branches to be up to date before merging」：否则 `main` 每前进一次，所有待合并 PR 都要重跑；合并后的问题由 `main` 上的自动运行兜底。
- 开发过程中的快速反馈靠本地运行 `ci/` 中的脚本（本文 §2）。
- 并发组：`ci-${{ github.event.pull_request.number || github.ref }}`，同一 PR 的新提交取消正在运行的旧任务；`main` 上的运行不取消。
- 默认权限 `contents: read`，没有移除标签所需的写权限。所有第三方 action 用 **commit SHA** 钉住（Dependabot 负责升级）。

### 4.2 Job 一览

```
            ┌──────────┐
 changes ──►│ lint     │ (ubuntu)
   │        ├──────────┤
   │        │ test-host│ (ubuntu)
   │        ├──────────┴──────────────┐
   └───────►│ windows (build+test+smoke)│ (windows-2022) ──► package (条件触发, windows-2022)
            └─────────────────────────┘
                                   全部 ──► ci-ok（唯一的必需检查）
```

| Job | Runner | 内容 | 预计耗时（有缓存） |
| --- | --- | --- | --- |
| `changes` | ubuntu | `ci/changes.sh`：树中没有 `Cargo.toml`（产品代码尚未合入 `main`）或只改了文档时输出 `build=false`；CI-2 起再判断是否改了打包相关路径 | < 30 s |
| `lint` | ubuntu | `ci/rust-licenses.sh --check`：安装精确版本 cargo-about 0.9.3，重新生成并比较 Rust 依赖许可清单；`ci/lint.sh`：`cargo fmt --all --check`；`cargo clippy --workspace --all-targets -- -D warnings`（Linux 上只覆盖可移植代码；不编译原生 C 代码） | 3 min |
| `test-host` | ubuntu | 获取 third_party → `cargo test --workspace --locked`。Linux 上 gcc 可以编译 playfair 与 fdk-aac，**原生代码在这里被真正测试**（AAC-ELD 解码、FairPlay 测试向量）；同时守住「可移植 crate 不得引入 Windows API」的规则（Agents.md §6.1）。`ci/test.sh` 确认原生组件被编译（本文 §3 C1）；随后 `ci/msrv.sh` | 4 min |
| `windows` | windows-2022 | 见本文 §4.3 | 8–10 min |
| `package`（CI-2） | windows-2022 | `push` 到 `main` 时总是运行；PR 上仅当 `ci/changes.sh` 输出 `package=true` 时运行（改动涉及 `installer/`、`ci/package.ps1` / `install-test.ps1` / `nsis.ps1` / `smoke.ps1`、third_party 获取与许可证、`crates/app/res/`、`crates/app/build.rs`、`assets/`、`Cargo.toml`（workspace 版本）、`ci.yml` / `_package.yml`）；调用 `_package.yml`（本文 §6、§7） | 6 min |
| `ci-ok` | ubuntu | `needs` 上述全部，`if: always()`，任一 job 失败或被取消则失败；因 `build=false` 跳过视为通过 | < 10 s |

- **只改文档**（`docs/**`、任意 `*.md`、`LICENSE*`）时，编译类 job（含 `lint`）全部跳过，`ci-ok` 仍会报告结果，因此分支保护只需要把 `ci-ok` 设为必需检查。只改文档的 PR 同样自动触发（耗时 ~3 分钟）。
- **不跑 macOS job**：macOS runner 按 10 倍分钟数计费，而交叉编译（`cargo xwin`）是开发者本地的工作方式，Windows job 已覆盖 MSVC 目标。
- **MSRV**：`ci/msrv.sh` 以 `Cargo.toml` 中的 `rust-version` 跑一次 `cargo check --workspace`（只 check、不 test，跳过原生 C 编译），保证声明真实。**实测**（2026-11-19）：`Cargo.lock` 中的 `idna_adapter`、`icu_*` 2.4 需要 Rust **1.88**，1.80 无法构建，`rust-version` 已改为 `1.88`（本文 §11 Q3）。 2026-11-20：aes 0.9 需要 Rust **1.89**，`rust-version` 随之改为 `1.89`。 eframe 0.37 需要 Rust **1.95**，`rust-version` 随之改为 `1.95`。

### 4.3 `windows` job 步骤

环境：`CARGO_TERM_COLOR=always`、`CARGO_INCREMENTAL=0`、`RUSTFLAGS` 不额外设置（`.cargo/config.toml` 中的 `+crt-static` 必须生效，覆盖 `RUSTFLAGS` 会把它冲掉）。

| # | 步骤 | 失败条件 |
| --- | --- | --- |
| 1 | `actions/setup`：安装钉住的工具链、恢复 Rust 缓存、恢复 / 获取 third_party | 获取失败或 SHA 不符 |
| 2 | `ci/lint.sh --no-fmt`：clippy（MSVC 目标，覆盖全部 `#[cfg(windows)]` 代码） | 任何警告 |
| 3 | `ci/test.sh` | 测试失败；原生组件未被编译 |
| 4 | `ci/build-release.ps1`：`cargo build --release --locked -p app` | 编译失败；原生组件未被编译；设置了 `RUSTFLAGS` |
| 5 | `ci/pe-check.ps1 -Exe <exe>` | 见本文 §5.1 |
| 6 | `ci/smoke.ps1 -Exe <exe>` | 见本文 §5.2 |
| 7 | 把 `IOS-screen-mirror.exe` 与 `third_party/LICENSES/` 一起上传为 workflow artifact（保留 7 天），供 `package` 使用；失败时额外上传冒烟测试的日志目录与 crash 目录 | — |

步骤 2–4 共用同一个 target 目录。Clippy 使用 debug profile，测试也是 debug，release 只编译一次。

---

## 5. 冒烟测试

冒烟测试回答一个问题：**这个 exe 在一台没有 GPU、没有声卡、没有 iPhone 的干净 Windows 上，能不能正常启动、对外提供服务，并干净退出？** 它不验证投屏画面。

### 5.1 静态检查（`ci/pe-check.ps1`）

| # | 检查 | 依据 |
| --- | --- | --- |
| P1 | PE 为 x64、GUI 子系统 | §15.4 |
| P2 | 导入表中 **没有** `VCRUNTIME*.dll`、`MSVCP*.dll`、`api-ms-win-crt-*.dll`、`ucrtbase.dll` | 静态 CRT（§15.4） |
| P3 | `VERSIONINFO` 的 `ProductVersion` / `FileVersion` 等于 workspace 版本，`ProductName` 为 `ios-screen-mirror` | §15.4 |
| P4 | 内嵌清单包含 `requestedExecutionLevel level="asInvoker"`、PerMonitorV2、Windows 10 `supportedOS` | §15.4、Agents.md §6.4 |
| P5 | exe 大小记录到 job summary（与上一版本对比的警告留到 CI-2 有发布基线后再加） | 低占用定位 |

脚本直接解析 PE 头、节表和导入表（含延迟导入），不依赖 `dumpbin`（不需要 VS 开发者命令行环境）；VERSIONINFO 用 .NET `FileVersionInfo` 读取；清单以明文形式保存在资源节中，直接搜索。

### 5.2 运行冒烟（`ci/smoke.ps1`）

每次运行创建独立的临时 `APPDATA` / `LOCALAPPDATA`，以这两个环境变量启动 exe。所有等待都有超时，整个冒烟测试上限 3 分钟。

| # | 用例 | 通过条件 |
| --- | --- | --- |
| S1 | `--version`（重定向标准输出） | 退出码 0，输出中的版本与 workspace 一致。**待 C2 实现后加入**，目前由 P3 检查版本 |
| S2 | `--bogus` | 退出码 2 |
| S3 | 无参数启动（托盘模式） | 15 s 内出现命名管道 `\\.\pipe\ios-screen-mirror-<SID>` |
| S4 | IPC `hello` | 返回 `hello_ok`，`PROTOCOL_VERSION` 一致 |
| S5 | IPC `get_config` | 返回 `config` |
| S6 | IPC `list_gpus` | 正常返回（预期只有 Basic Render Driver / WARP），不报错 |
| S7 | IPC `list_audio_devices` | 正常返回（预期空列表）——覆盖「没有任何音频设备」的路径（§6.3） |
| S8 | IPC `get_status` | 状态为空闲；控制端口在 7000–7199 范围内。空闲时只绑定控制端口，事件 / 时钟 / 视频 / 音频端口在 SETUP 时才绑定，此前为 0（为 0 或在范围内均可） |
| S9 | `/info` 握手前半段：分别经 `127.0.0.1` 与 `::1` 连接控制端口，发送 `GET /info RTSP/1.0`，解析 binary plist | 200 响应；`deviceid`、`features`、`name`、`pi`、`pk` 等字段存在且与 `identity.toml` 一致（双栈监听，§4.2） |
| S10 | 端口占用：第一轮退出后，脚本以双栈方式占住 7000，再次启动 exe | 控制端口不再是 7000，S9 在新端口上通过（§4.2 端口后移）；`identity.toml` 中的 `pi` 与第一轮相同 |
| S11 | 第二次启动 exe | 第二个进程在 10 s 内退出，第一个进程仍在运行（单实例，§10） |
| S12 | 空闲采样：静置 10 s，读取进程 CPU 时间增量与工作集 | **初期只记录到 job summary 并在超出时警告**：CPU 时间增量 > 100 ms、工作集 > 15 MB（§2）。M8 正式测量后改为失败（本文 §11 Q2） |
| S13 | IPC `shutdown` | 进程 5 s 内退出，退出码 0 |
| S14 | 事后检查 | `crash\` 目录为空；日志中没有 `ERROR` 级别记录和 `panicked at`。唯一例外记为警告：`settings*.log` 中设置窗口因「requires opengl 2.0+」退出（见下文「首次 runner 运行结果」） |

说明：

- **mDNS**（§16 #2 尚未验证）：CI-1 不检查 mDNS 发布。`get_status` 返回的 `problems`（含 `mdns_failed`）会记录在 job summary 中；§16 #2 在真机上验证后，再决定是否加入 `DnsServiceBrowse` 检查。
- **执行顺序**：S2 → S3–S9 → S12 → S11 → S13 → S10（第二轮）→ S13 → S14。S12 放在 S11 之前，避免二次启动打开的设置窗口影响空闲采样；S11 打开的设置子进程在第一轮结束后被清理。
- **首次 runner 运行结果**（2026-11-19，windows-2022）：S2–S13 全部通过；runner 无 GPU 与声卡，`list_gpus` 返回 `cpu_only: true`，`list_audio_devices` 为空，状态中的问题为 `public_network`、`cpu_decode`。
  - **S12**：空闲 10 s CPU 时间 0 ms；工作集 19.8 MB，**超出 15 MB 预算**（按 Q2 只警告），留待 M8 测量与优化。
  - **设置窗口无法打开**：S11 的二次启动会打开设置窗口，而 eframe 的 glow 后端需要 OpenGL 2.0+；没有 GPU 驱动的 Windows 只有系统自带的 OpenGL 1.1，设置子进程记录 ERROR 后退出（主进程不受影响）。这同样会发生在没有 GPU 驱动的虚拟机和远程桌面会话中（§5.2.2 明确支持虚拟机），属于**产品问题**，需单独决策（例如改用 wgpu 后端以使用 D3D / WARP，或附带软件 OpenGL）。在修复前，S14 把这一条记为警告而不是失败。
- **shutdown 回复**：主线程把 `ok` 交给 IPC 线程后立即退出消息循环，进程可能在回复写出前结束，因此 S13 以退出码为准，管道被关闭不算失败。
- **防火墙**：托管 runner 上 Windows 防火墙的状态不可控。冒烟测试只连接回环地址，不依赖入站规则；`--firewall add/remove` 在本文 §7 安装测试中验证（runner 以管理员运行）。
- **托盘**：见本文 §3 的 C6。托管 runner 上 Explorer 是否在运行需要实测；若 `Shell_NotifyIcon` 在 runner 上始终失败，S3–S14 仍然有效。
- 同一套冒烟测试也在本文 §7 中针对 **已安装** 的 exe 再跑一次（此时状态中的安装方式应为「安装版」，§15.10）。

---

## 6. 打包（`_package.yml` / `ci/package.ps1`）

### 6.1 输入与输出

- 输入：`windows` job 上传的 release exe（**不重新编译**，保证测过的就是发出去的），third_party 中的许可证文本，`installer/`。
- 输出（§15.1 命名）：

| 文件 | 内容 |
| --- | --- |
| `IOS-screen-mirror-<ver>-windows-x64-setup.exe` | NSIS 安装包，内含 `IOS-screen-mirror.exe`、`uninstall.exe`（NSIS 生成）、`LICENSES\` |
| `IOS-screen-mirror-<ver>-windows-x64-portable.zip` | 顶层目录 `IOS-screen-mirror-<ver>\`，内含 `IOS-screen-mirror.exe`、`LICENSES\`、`README.txt`（中英文简要说明，含 SmartScreen 提示，§15.4） |
| `IOS-screen-mirror-<ver>-source.zip` | 可选的手动输入：`package.ps1 -Source` 只把它的校验和写入 `SHA256SUMS.txt`；`release.yml` 不生成或发布源码包 |
| `SHA256SUMS.txt` | 本地打包输出的上述文件 SHA-256，格式与 `sha256sum` 输出一致（`<hash>  <文件名>`），可直接 `sha256sum -c`；不上传为 workflow artifact 或 Release 附件 |

- **artifact 形式**：只有安装包和便携版两个文件会上传。每个文件用 `actions/upload-artifact` 的 `archive: false` 单独上传，artifact 名就是文件名，在 Actions 页面下载得到的就是该文件本身（`.exe` 不会被套进 zip）。同一次运行内 artifact 名唯一，因此 `_package.yml` 每次运行只调用一次。下载时用 `skip-decompress: true`，避免 `.zip` 文件被自动解压。

- 两类包（§15.1.1）：
  - **开发包**（`ci/package.ps1` 默认，`-PreRelease <标识>`，本地默认 `local`）：PR / main 上产出的版本号为 `<workspace 版本>-ci.<run_number>`（例如 `0.0.1-ci.42`），只作为 artifact 保留 14 天，不进入 Release。以 `makensis -DDEV_BUILD` 构建：安装 / 卸载程序写 `%TEMP%\ios-screen-mirror-setup.log`，界面标注 development build。
  - **发布包**（`ci/package.ps1 -Release [-Tag vX.Y.Z]`，只由 `release.yml` 使用）：版本号就是 workspace 版本（可以本身带预发布标识，如 `0.1.0-rc.1`），不定义 `DEV_BUILD`，不写任何日志。只有 tag 触发的运行会把它发布（本文 §8）。`-Release` 不能与 `-PreRelease` 同用，`-Tag` 只能与 `-Release` 同用。
- 安装包中写入注册表的 `Version`（§15.6）就是包的版本号，两类包相同处理。`ci/package.ps1` 在 `$GITHUB_OUTPUT` 中输出 `kind=dev|release`。

### 6.2 NSIS 构建

- **NSIS 版本钉住**：不依赖 runner 镜像自带的 NSIS（版本会随镜像变化）。从 NSIS 官方 SourceForge 下载固定版本的 zip（当前 3.13），校验 SHA-256 后解压到 `.ci-tools/`（`ci/nsis.ps1`，workflow 缓存该目录）。非 Windows 上（开发者本地）改用 PATH 中同版本的 `makensis`（Homebrew 的 `makensis` 3.13 附带的 stub 与插件和官方 zip 字节一致）。
- **UAC 插件**（§15.5 双进程结构）：钉住版本（0.2.4c，zlib 许可），zip 的 SHA-256 写在 `installer/plugins.lock` 中，构建时下载并校验；同时缓存。
- 版本号、文件名、语言等全部由 `ci/package.ps1` 通过 `makensis /D` 传入，`.nsi` 中不写死版本。
- 构建时设置 `makensis /WX`（警告视为错误）与 `/INPUTCHARSET UTF8`（脚本与语言文件为带 BOM 的 UTF-8）。唯一关闭的警告是 9000（文件名含 `setup` 会触发 Windows 安装程序检测）：§15.1 规定了 `-setup.exe` 后缀，而 NSIS 生成的清单已声明 `requestedExecutionLevel`，该检测不会生效。
- **v0.0.1 不签名**（§15.4）。签名在发布流程中预留为独立步骤（本文 §8.3）。

### 6.3 版本号一致性

`ci/package.ps1` 在打包前检查：workspace `version` = exe 的 `VERSIONINFO`；包的版本由 workspace 版本得出（发布包相同，开发包追加预发布标识），发布包带 `-Tag` 时还要求 tag 去掉 `v` 后等于包的版本。任一不一致即失败。NSIS 的数字版本资源（`VIProductVersion`）取版本号中预发布标识之前的 `x.y.z`，因此 workspace 版本本身带预发布标识（`0.1.0-rc.1`）时同样可以打包。

---

## 7. 安装测试（`ci/install-test.ps1`）

在打包 job 内、托管 Windows runner 上执行（runner 账户为管理员，UAC 不弹窗）。每个用例前后都对照 §15.11 的「系统改动总览」做快照比对：

> 快照内容：`HKLM\Software\ios-screen-mirror`、`HKLM\...\Uninstall\ios-screen-mirror`、`HKCU\...\Run\ios-screen-mirror`、防火墙规则组 `ios-screen-mirror`、所有用户开始菜单与当前用户桌面的 `.lnk`、安装目录、`%APPDATA%` / `%LOCALAPPDATA%` 下的数据目录。

为测试升级和降级，`ci/install-test.ps1` 用便携版 zip 中的 exe 与许可证，经 `ci/package.ps1 -VersionOverride` 在同一 job 中额外构建一个「下一版本」安装包（只改版本号，内容相同）。版本号为补丁号加一、预发布标识为 `ci.next`：`0.0.1-ci.42` → `0.0.2-ci.next`，`0.0.1` → `0.0.2-ci.next`，在 CI 与正式发布两种情况下都比被测版本新（SemVer 优先级）。

卸载用例按 NSIS 内部的做法，从 `uninstall.exe` 的副本以 `_?=<安装目录>` 运行，这样脚本能等待卸载结束并取得真实退出码（直接运行 `uninstall.exe` 会立即返回）。用例的实际执行顺序为 I1、I2、I4–I8、I3、I9–I11（I3 需要先卸载才能安装到新目录）。脚本会真正改动系统并删除当前用户的数据目录，在 GitHub Actions 之外必须加 `-ThisMachineIsDisposable` 才会运行。

| # | 用例 | 通过条件 |
| --- | --- | --- |
| I1 | `setup.exe /S` 全新安装 | 退出码 0；快照与 §15.6 一致（注册表各值、开始菜单快捷方式及其 AppUserModelID、防火墙规则组存在且限定程序路径与 `LocalSubnet`）；默认不写自启、不建桌面快捷方式；静默模式默认不启动程序；开发包写出 `%TEMP%\ios-screen-mirror-setup.log`，发布包（`-Release`）不写（§15.1.1） |
| I2 | 对已安装的 exe 运行本文 §5.2 冒烟测试 | 全部通过，状态中的安装方式为「安装版」 |
| I3 | `/S /AUTOSTART=1 /DESKTOPSHORTCUT=1 /D=C:\测试 目录\ism`（含空格和中文） | 安装到该目录；自启项与桌面快捷方式指向该目录下的 exe |
| I4 | 同版本再次 `/S` → 修复 | 退出码 0，文件与注册表被重建 |
| I5 | 程序运行中，用「下一版本」安装包 `/S` 升级 | 运行中的程序经 IPC `shutdown` 退出；沿用原安装目录；`Version` 更新；`.backup\` 不残留；用户数据未被改动 |
| I6 | 用旧版本安装包 `/S` 降级 | 退出码 3，系统状态不变 |
| I7 | `/S /ALLOWDOWNGRADE` 降级 | 退出码 0，版本回退 |
| I8 | `uninstall.exe /S` | 退出码 0；除用户数据外 §15.11 中的改动全部消失 |
| I9 | 重新安装后 `uninstall.exe /S /PURGE` | 用户数据目录也被删除 |
| I10 | 便携版：解压 zip，运行 `--firewall add`，再运行 `--cleanup --purge` | 规则组被添加后又删除；自启项与用户数据被清理（§15.10） |
| I11 | 便携版添加规则后，安装再卸载安装版 | 卸载时一并删除便携版添加的规则（§15.8） |

**留在人工矩阵（§14）中的项**：安装界面交互、UAC 选择「否」、使用其他管理员账号提权、多用户、文件占用导致 3010、升级中途强制失败的回滚、ARM64 提示、Windows 10 1809 / 22H2 与低于 1809 的拒绝安装。发布前在虚拟机快照上手动执行，结果记入 Release 说明（本文 §8.2）。

---

## 8. `release.yml`：发布

### 8.1 触发

- 推送 tag `v*.*.*`（tag 必须指向 `main` 上的提交，workflow 中校验 `git merge-base --is-ancestor`）。**这是发布包唯一的发布途径**（§15.1.1）。PR 一律 squash 合并，tag 打在发布 PR 合入后 `main` 上的那个提交，而不是 PR 分支上的提交（后者不在 `main` 上，verify 会失败）。
- `workflow_dispatch`，参数 `dry_run`（默认 `true`）：执行全部步骤但不创建 Release，两个发布文件作为 artifact 保留，用于发布前演练。

### 8.2 流程

`verify` job 先安装精确版本 cargo-about 0.9.3 并运行 `ci/rust-licenses.sh --check`，确保发布包的 Rust 依赖许可清单与 `Cargo.lock` 同步，再执行 `ci/release-verify.sh`。

```
verify ─► build (windows-2022) ─► package + install-test (_package.yml) ──┬► release (ubuntu)
                                                                            └► cleanup (ubuntu)
```

| Job | 内容 |
| --- | --- |
| `verify` | `ci/release-verify.sh`：tag = `v` + workspace 版本；`Cargo.lock` 无改动（`cargo metadata --locked`）；tag 指向 main；`CHANGELOG.md` 中有 `## [<版本>] - YYYY-MM-DD` 一节与 `[<版本>]: https://…` 对比链接（AGENTS.md §6.6 的发布步骤）；不在 tag 上时只允许 dry run |
| `build` | 与 `ci.yml` 的 `windows` job 相同的全部步骤（clippy、测试、release 构建、`pe-check`、冒烟），**不使用 Rust 构建缓存**（发布构建从干净状态开始，避免缓存污染） |
| `package` | 调用 `_package.yml`（`release: true`）构建**发布包**（§15.1.1：版本号为正式版本、不加 `-ci` 后缀，无安装日志），执行本文 §7 全部安装测试；只上传安装包和便携版 |
| `cleanup` | 打包成功后经 GitHub API 删除 `build` 交给 `package` 的中间 exe artifact（`release-exe-<sha>`，其内容已在安装包与便携版中），使运行页面只剩两个发布文件；权限 `actions: write`。打包失败时保留，便于排查 |
| `release` | 仅 tag 推送（或在 tag 上手动运行且关闭 `dry_run`）时运行。权限 `contents: write`。下载两个文件（`skip-decompress`），检查文件名与数量，用 `gh release create --draft --verify-tag` 创建 **草稿** Release（版本带预发布标识时同时标为 pre-release），按安装包、便携版的顺序附加两个文件；重跑时若该 tag 的草稿已存在则替换其文件与正文，并删除旧的自定义源码包和 `SHA256SUMS.txt`，已发布的 Release 绝不改动（报错，需要打新版本）；正文由 `ci/release-notes.sh` 生成：CHANGELOG 中该版本一节、变更摘要（Conventional Commits 自上一个 tag 起的 `feat` / `fix`）、两个附件说明、「未签名，SmartScreen 会提示」说明、人工测试矩阵的勾选清单 |

两个发布文件同时作为同名 artifact 保留 30 天（dry run 的产物也在这里）。

草稿由维护者在完成人工测试矩阵（§14）后手动点「Publish」。仓库以 GPL-3.0-only 公开，Release 安装包和便携版对应的完整源码由同一 tag 的公开仓库提供。

### 8.3 预留：代码签名

对外分发前接入（§15.4）：在 `package` job 内、NSIS 构建前签名 `IOS-screen-mirror.exe`，NSIS 生成 `uninstall.exe` 时通过 `!uninstfinalize` 签名，最后签名安装包本身。凭据（Azure Trusted Signing 或证书）只放在受保护的 GitHub Environment `release` 中，仅 tag 触发的运行可访问。

---

## 9. 缓存、安全与成本

### 9.1 缓存

| 缓存 | 键 | 说明 |
| --- | --- | --- |
| Rust 构建 | `Swatinem/rust-cache`，按 job 名 + 工具链 + `Cargo.lock` | 只在 `main` 上保存，PR 只读取，避免缓存被各 PR 挤占（每个仓库 10 GB 上限） |
| NSIS + UAC 插件 | `hashFiles('installer/plugins.lock')` + NSIS 版本 | — |

third_party 已纳入 Git，不再使用 Actions 缓存；每次 checkout 都包含锁文件对应版本的源码，`ci/third-party.sh` 再校验上游 tag 与 commit。

### 9.2 安全

- 默认 `permissions: contents: read`；写权限按 job 单独授予。`release` job 有 `contents: write`，`cleanup` job 有 `actions: write`；月度 `third-party-update` job 仅在创建分支、PR 和显式启动 CI 时具有 `contents: write`、`pull-requests: write`、`actions: write`，不自动合并。
- 第三方 action 一律钉 commit SHA；Dependabot 每周对 `github-actions` 与 `cargo` 发 PR。
- 所有下载（third_party、NSIS、UAC 插件）都校验 commit SHA 或文件 SHA-256。
- 公开仓库接受 fork PR，所有 PR 自动运行只读 CI，不使用 `pull_request_target`；第三方更新 PR 由更新 workflow 显式触发 `workflow_dispatch`，规避 `GITHUB_TOKEN` 事件不启动新 workflow 的限制。
- 冒烟测试生成的 `identity.toml` 在临时目录中、随 runner 销毁，失败时上传的日志 artifact **不包含** `identity.toml`。

### 9.3 Runner 耗时估算

**本地实测基线**（2026-11-18，Apple M4，`-j2` 模拟 2 核 runner，全新 target 目录，third_party 已就绪）：

| 命令 | 冷构建 | 热构建 |
| --- | --- | --- |
| `cargo test --workspace --no-run`（主机，含 fdk-aac / playfair C 编译） | 57 s | 3 s（只改 `airplay`） |
| 运行全部测试 | 5 s | — |
| `cargo clippy --workspace --all-targets`（主机，复用 test 的依赖） | 23 s | — |
| `cargo check --workspace --all-targets --target x86_64-pc-windows-msvc`（交叉，不含 C） | 43 s | — |
| 再跑 MSVC clippy（复用 check） | 4 s | — |

**换算到 GitHub 托管 runner**：标准 runner 为 2 vCPU，单核性能按 M4 的 1/3 估计；Windows 再乘 1.5（Defender 实时扫描、NTFS 小文件、MSVC 编译 fdk-aac 较慢）。release 构建（thin LTO + `codegen-units = 1`）按同等 debug 构建的 2 倍估计。另加检出、安装工具链、恢复缓存的固定开销（Linux ~1 min，Windows ~2 min）。每个 job 单独计时、向上取整到分钟。

| Job | 冷（缓存未命中） | 热（缓存命中，只改业务代码） |
| --- | --- | --- |
| `changes` + `ci-ok` | 2 min | 2 min |
| `lint`（Linux） | 3 min | 2 min |
| `test-host`（Linux，含 MSRV check） | 5 min | 3 min |
| `windows`：clippy 3 + test 4 + release 7 + 冒烟 2 + 固定开销 2 | 18 min | 9 min |
| **单次运行计费分钟**（Windows ×2） | 10 + 36 = **~46** | 7 + 18 = **~25** |
| 只改文档 | ~3 | ~3 |
| 额外触发 `package`（打包 + 安装测试，Windows） | +12（×2 后） | +12 |
| 一次发布（release 不使用构建缓存） | ~60 | — |

- 缓存只在 `main` 上保存，因此改了 `Cargo.lock` 的 PR、以及 `main` 缓存过期（7 天未访问）后的第一次运行是冷构建；其余绝大多数运行是热构建。
- **PR 自动触发后，分钟数与推送次数和合并次数有关**：

| 来源 | 每次计费分钟 | 次数 / 月（示例） | 小计 |
| --- | --- | --- | --- |
| PR 自动触发（平均每个 PR 运行 1.5 次） | ~25 | 30 个 PR × 1.5 = 45 | ~1,125 |
| 合并后 `main` 自动运行（含 `package` 打包 + 安装测试） | ~37 | 30 | ~1,110 |
| 发布 | ~60 | 1 | ~60 |
| **合计** | | | **~2,300** |

  PR 每次推送都自动运行会增加 runner 使用量，因此同一 PR 的旧运行会被新提交取消；只改文档时跳过编译 job。`main` 上每次合并都打包并跑安装测试（本文 §11 Q8），保证 `main` 的任意提交都有经过测试的安装包。

**降本选项**：

1. 只改文档时跳过编译 job；同一 PR 再次触发时取消旧运行。
2. 改用自托管 Windows runner（不消耗托管分钟数，但需要维护机器，且自托管 runner 的计费政策可能变化，接入前需确认）。

> **已否决**：PR 冒烟改用不开 LTO 的 `ci-release` profile（可省约 6 分钟 / 次运行）。原因：冒烟测试必须针对与发布完全相同的构建配置（thin LTO + `codegen-units = 1`），LTO 引入的问题要在 PR 阶段就暴露（本文 §11 Q6）。

> 以上为外推估算。CI-1 上线后以前 20 次真实运行的 job 耗时替换本节数字，并据此决定 Q1。GitHub 的计费规则（倍率、免费额度）以组织 Billing 页面为准。

---

## 10. 分阶段实施

| 阶段 | 内容 | 对应里程碑 |
| --- | --- | --- |
| **CI-1** | `rust-toolchain.toml`、本文 §3 C1 / C3、`ci/` 脚本（lint / test / msrv / build / pe-check / smoke）、`ci.yml`（不含 `package`）、Dependabot、分支保护必需检查 `ci-ok` | **已实现**；待 runner 实测。C2 待做 |
| **CI-2** | `installer/`（C7）、C4、`ci/package.ps1` / `ci/install-test.ps1`、`_package.yml`、`release.yml` | M9。**已实现**；待 runner 实测（`ci.yml` 的 `package` job 与 `release.yml` 的 dry run） |
| **CI-3**（以后） | 自托管 Windows 硬件 runner（真实 GPU + 声卡），夜间运行：MF 硬解冒烟（喂入录制好的 H.264 / H.265 码流与 AAC-ELD 音频，不需要 iPhone）、PresentMon 性能回归、2 小时长稳；再往后接入固定的测试 iPhone 做真机发现与投屏 | M8 之后 |

**接入时修复的问题**（2026-11-19，接收端代码合入 `main` 后，在 CI-1 的 PR 中修复）：

| 检查 | 原状 | 处理 |
| --- | --- | --- |
| `cargo fmt --check` | 56 个文件未格式化 | 全部格式化（单独提交，无代码改动） |
| clippy `-D warnings` | 主机与 MSVC 共 21 处 | 修复，无行为改动；音频 `Msg::Frame` 的 `large_enum_variant` 因「媒体路径不做每帧堆分配」显式 `allow` |
| MSRV | 声明 1.80，实际需要 1.88 | `rust-version` 改为 1.88 |

CI-3 中「喂入录制码流」需要先把真机抓包得到的码流存档（与 Agents.md §5.3 第 3 条要求的测试向量同源），因此 M1–M3 实机调试时就应把抓包数据按约定保存下来。

---

## 11. 待确认事项

| # | 问题 | 结论 / 状态 |
| --- | --- | --- |
| Q1 | GitHub 组织的计费方案与可接受的 Actions 分钟预算 | **待定**：先实测单次 PR 的分钟数（本文 §9.3），再决定 runner 方案 |
| Q2 | 空闲 CPU / 内存（S12）超标时是警告还是失败 | **已确认**：初期只警告；M8 完成正式测量后改为失败 |
| Q3 | 是否用 `rust-toolchain.toml` 钉住 Rust 版本；是否继续维护 MSRV | **已确认**：钉住具体 stable 版本（当前 1.98.1，每季度人工升级一次）；保留 MSRV 检查。实测当前依赖需要 1.88，`rust-version` 已从 1.80 改为 1.88 |
| Q4 | 安装包 `Publisher`（§15.6） | **已确认**：`OBG-tech` |
| Q5 | Release 是否需要人工点「Publish」 | 默认需要：CI 只创建草稿 |
| Q6 | PR 冒烟是否用不开 LTO 的 profile 省分钟数 | **已确认**：不用，PR 与发布使用同一 release profile（完整 thin LTO） |
| Q7 | PR 上的 CI 是否每次推送都自动运行 | **已确认**：自动。创建、重新打开和每次推送新提交都运行；`ci-ok` 为必需检查，合并前必须在最新提交上通过；`main` 推送仍自动运行（本文 §4.1） |
| Q8 | `main` 推送是否每次都打包 + 安装测试 | **已确认**：每次都做（约 360 分钟 / 月），不按路径过滤 |
