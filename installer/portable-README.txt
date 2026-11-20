ios-screen-mirror @VERSION@ - portable / 便携版
================================================

English
-------

AirPlay screen-mirroring receiver for Windows 10 1809+ / Windows 11 (x64).
On an iPhone or iPad on the same network, open Control Center, tap
Screen Mirroring and pick this PC.

- Run ios-screen-mirror.exe. Nothing is installed; settings and paired
  devices are stored in %APPDATA%\ios-screen-mirror and
  %LOCALAPPDATA%\ios-screen-mirror (shared with the installed version).
- Windows Firewall: when the rules are missing, the tray icon shows a
  warning with "Allow"; it asks once for administrator rights.
- This build is not code-signed. Windows SmartScreen may say "Windows
  protected your PC" / "Unknown publisher": choose "More info" ->
  "Run anyway". Check the file against SHA256SUMS.txt from the release first.
- To remove it: Settings window -> About -> "Remove system changes" (removes
  the firewall rules and the autostart entry, optionally your settings),
  then delete this folder.
- Third-party licenses are in LICENSES\.

简体中文
--------

适用于 Windows 10 1809+ / Windows 11（x64）的 AirPlay 投屏接收端。
在同一网络中的 iPhone 或 iPad 上打开「控制中心」，点「屏幕镜像」，选择这台电脑。

- 直接运行 ios-screen-mirror.exe，无需安装。设置和已配对设备保存在
  %APPDATA%\ios-screen-mirror 与 %LOCALAPPDATA%\ios-screen-mirror（与安装版共用）。
- Windows 防火墙：缺少放行规则时托盘会提示并提供「一键放行」，需要确认一次管理员权限。
- 本版本未进行代码签名，Windows SmartScreen 可能提示「Windows 已保护你的电脑」或
  「未知发布者」：点「更多信息」→「仍要运行」。运行前请先用发布页的
  SHA256SUMS.txt 校验文件。
- 移除方法：设置窗口 →「关于」→「移除系统改动」（删除防火墙规则和开机自启项，
  可选同时删除设置），然后删除本文件夹。
- 第三方许可证见 LICENSES\ 目录。
