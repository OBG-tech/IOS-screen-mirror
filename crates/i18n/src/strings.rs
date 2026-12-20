use crate::Lang;

macro_rules! strings {
    ( $( $name:ident { zh: $zh:literal, en: $en:literal $(,)? } )* ) => {
        /// Translation key. Each variant carries both a zh-CN and an en-US text.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Key { $( $name, )* }

        impl Key {
            pub const ALL: &'static [Key] = &[ $( Key::$name, )* ];

            pub const fn text(self, lang: Lang) -> &'static str {
                match lang {
                    Lang::ZhCn => match self { $( Key::$name => $zh, )* },
                    Lang::EnUs => match self { $( Key::$name => $en, )* },
                }
            }
        }
    };
}

strings! {
    AppName { zh: "ios-screen-mirror", en: "ios-screen-mirror" }

    // ---- tray menu (§8.1) ----
    TrayCurrent { zh: "当前：{0}（{1}）", en: "Current: {0} ({1})" }
    TrayDisconnect { zh: "断开当前投屏", en: "Disconnect" }
    TrayAudioOutput { zh: "音频输出", en: "Audio output" }
    TrayFollowSystem { zh: "跟随系统默认", en: "System default" }
    TrayAlwaysOnTop { zh: "窗口置顶", en: "Always on top" }
    RefreshDiscovery { zh: "刷新设备发现", en: "Refresh discovery" }
    RefreshingDiscovery { zh: "正在刷新设备发现…", en: "Refreshing discovery…" }
    DiscoveryRefreshed { zh: "已重新发布「{0}」，请在屏幕镜像中查找。", en: "Re-advertised \"{0}\". Look for it in Screen Mirroring." }
    TraySettings { zh: "设置…", en: "Settings…" }
    TrayAutostart { zh: "开机自启", en: "Start with Windows" }
    TrayExit { zh: "退出", en: "Exit" }

    // ---- tray status tooltips ----
    StatusIdle { zh: "空闲，等待投屏", en: "Idle, waiting for a device" }
    StatusMirroring { zh: "正在投屏：{0}", en: "Mirroring: {0}" }
    WarnPublicNetwork { zh: "当前网络为公用网络，iOS 设备可能无法连接", en: "Current network is Public; iOS devices may fail to connect" }
    WarnCpuDecode { zh: "未检测到可用的硬件解码，已使用 CPU 解码，CPU 占用会明显升高", en: "No hardware decoder available; using CPU decoding (higher CPU usage)" }
    WarnGpuFallback { zh: "指定的解码 GPU 不可用，已临时使用自动选择", en: "Selected decode GPU unavailable; temporarily using automatic selection" }
    WarnAudioFallback { zh: "指定的音频设备不可用，已临时使用系统默认设备", en: "Selected audio device unavailable; temporarily using system default" }
    WarnNewerConfig { zh: "配置来自更新的版本，本次使用默认设置运行", en: "Configuration is from a newer version; running with defaults" }
    ErrMdns { zh: "mDNS 服务注册失败，iOS 设备无法发现本机", en: "mDNS registration failed; iOS devices cannot discover this PC" }
    ErrPorts { zh: "所有端口都被占用（7000–7199）", en: "All ports in 7000–7199 are in use" }
    ErrFirewall { zh: "防火墙未放行，iOS 设备无法连接", en: "Firewall is blocking incoming connections" }

    // ---- notifications (§8.3) ----
    NotifyConnected { zh: "{0} 已开始投屏", en: "{0} started mirroring" }
    NotifyDisconnected { zh: "{0} 已断开", en: "{0} disconnected" }
    NotifyPinRequest { zh: "{0} 请求配对，请在 iOS 设备上输入 PIN", en: "{0} wants to pair; enter the PIN on the iOS device" }
    NotifyNameConflict { zh: "局域网中已有同名设备，已改名为「{0}」", en: "Name already in use on the network; renamed to \"{0}\"" }
    NotifyFixFirewall { zh: "点击此处放行防火墙", en: "Click here to allow through the firewall" }
    NotifySessionLost { zh: "投屏已中断，请重新投屏", en: "Mirroring was interrupted, please reconnect" }

    // ---- dialogs ----
    PinTitle { zh: "配对 PIN", en: "Pairing PIN" }
    PinBody { zh: "请在 {0} 上输入以下 PIN：", en: "Enter this PIN on {0}:" }
    SwitchTitle { zh: "投屏请求", en: "Mirroring request" }
    SwitchPrompt { zh: "{0} 请求投屏，是否切换？", en: "{0} wants to mirror. Switch to it?" }
    SwitchAccept { zh: "切换", en: "Switch" }
    SwitchReject { zh: "拒绝", en: "Reject" }

    // ---- mirror window (§5.4) ----
    WindowTitle { zh: "{0} — {1} {2}", en: "{0} — {1} {2}" }
    WindowCpuDecode { zh: "CPU 解码", en: "CPU decoding" }
    MenuFullscreen { zh: "全屏", en: "Fullscreen" }
    MenuExitFullscreen { zh: "退出全屏", en: "Exit fullscreen" }

    // ---- settings window (§8.2) ----
    SettingsTitle { zh: "ios-screen-mirror 设置", en: "ios-screen-mirror Settings" }
    TabGeneral { zh: "常规", en: "General" }
    TabSecurity { zh: "安全", en: "Security" }
    TabVideo { zh: "视频", en: "Video" }
    TabAudio { zh: "音频", en: "Audio" }
    TabWindow { zh: "窗口", en: "Window" }
    TabAbout { zh: "关于", en: "About" }
    SetDeviceName { zh: "设备名称", en: "Device name" }
    SetDeviceNameInvalid { zh: "名称为 1–63 字节，不能包含「.」「@」或控制字符", en: "1–63 bytes, must not contain '.', '@' or control characters" }
    SetLanguage { zh: "界面语言", en: "Language" }
    SetLangSystem { zh: "跟随系统", en: "Follow system" }
    SetAutostart { zh: "开机自启", en: "Start with Windows" }
    SetInterface { zh: "网卡", en: "Network interface" }
    SetAuto { zh: "自动", en: "Automatic" }
    SetRequirePin { zh: "需要 PIN 配对", en: "Require PIN pairing" }
    SetAllowPublic { zh: "允许在公用网络使用（需要管理员确认）", en: "Allow on Public networks (requires administrator)" }
    SetTrusted { zh: "已信任设备", en: "Trusted devices" }
    SetRemove { zh: "移除", en: "Remove" }
    SetNoTrusted { zh: "暂无", en: "None" }
    SetQuality { zh: "画质上限", en: "Maximum resolution" }
    SetFps { zh: "帧率", en: "Frame rate" }
    SetCodec { zh: "编码格式", en: "Codec" }
    SetCodecH264Only { zh: "仅 H.264", en: "H.264 only" }
    SetDecodeGpu { zh: "解码 GPU", en: "Decode GPU" }
    SetDecodeGpuNote { zh: "以本程序设置为准，不受 Windows「图形设置」影响；修改后下一次投屏生效。若所选显卡未连接窗口所在显示器，会有少量跨显卡拷贝开销。", en: "Overrides Windows Graphics settings; takes effect on the next session. If the GPU is not driving the window's monitor, a small cross-adapter copy is needed." }
    SetCpuDecode { zh: "CPU（软件解码）", en: "CPU (software decoding)" }
    SetHwCaps { zh: "硬件能力", en: "Hardware capabilities" }
    SetAudioDevice { zh: "输出设备", en: "Output device" }
    SetLatency { zh: "延迟模式", en: "Latency mode" }
    SetLatencyLow { zh: "低延迟", en: "Low latency" }
    SetLatencySync { zh: "同步优先", en: "A/V sync first" }
    SetAutoFullscreen { zh: "连接后自动全屏", en: "Fullscreen on connect" }
    SetOnTop { zh: "窗口置顶", en: "Always on top" }
    SetVersion { zh: "版本", en: "Version" }
    SetInstallKind { zh: "安装方式", en: "Installation" }
    SetInstalled { zh: "安装版", en: "Installed" }
    SetPortable { zh: "便携版", en: "Portable" }
    SetPorts { zh: "端口", en: "Ports" }
    SetOpenLogs { zh: "打开日志目录", en: "Open log folder" }
    SetFirewall { zh: "防火墙规则", en: "Firewall rules" }
    SetFirewallOk { zh: "已放行", en: "Allowed" }
    SetFirewallMissing { zh: "未放行", en: "Missing" }
    SetFix { zh: "一键放行", en: "Fix" }
    SetCleanup { zh: "移除系统改动", en: "Remove system changes" }
    SetPublicBanner { zh: "当前网络为公用网络，iOS 设备可能无法连接。", en: "This network is Public; iOS devices may not be able to connect." }
    SetOpenNetwork { zh: "打开网络设置", en: "Open network settings" }
    SetUsePublicAnyway { zh: "仍在公用网络使用", en: "Use on Public network anyway" }
    SetPublicConfirm { zh: "在公共场所，同一网络中的其他人也能向本机投屏或探测本机端口。确定继续？", en: "In public places, others on the same network can reach this PC's ports. Continue?" }
    SetReopen { zh: "主程序已更新，请重新打开设置", en: "The app was updated; please reopen Settings" }
    SetDisconnected { zh: "无法连接到主程序", en: "Cannot connect to the main program" }
    SetSave { zh: "保存", en: "Save" }
    Yes { zh: "是", en: "Yes" }
    No { zh: "否", en: "No" }
    Ok { zh: "确定", en: "OK" }
    Cancel { zh: "取消", en: "Cancel" }
}
