; ios-screen-mirror installer (design §15.5 - §15.9, ci-design §6.2).
;
; Built only by ci/package.ps1, which passes every value below with /D:
;   VERSION               package version, SemVer (e.g. 0.0.1 or 0.0.1-ci.42)
;   VERSION_NUM           numeric x.y.z.0 for the version resource
;   PAYLOAD_DIR           folder with IOS-screen-mirror.exe and LICENSES\
;   OUTFILE               output path of the setup exe
;   UAC_DIR               unpacked UAC plug-in (UAC.nsh, Plugins\x86-unicode)
;   ICON                  installer / uninstaller icon
;   IPC_PROTOCOL_VERSION  ism_common::ipc::PROTOCOL_VERSION
;   INSTALLER_DIR         absolute path of this folder (makensis resolves relative
;                         includes differently on Windows and macOS)
; Optional:
;   DEV_BUILD             development package (CI or local build, version with a
;                         pre-release such as 0.0.1-ci.42): writes the installer
;                         log %TEMP%\ios-screen-mirror-setup.log and says
;                         "development build" in the UI. Release packages (only
;                         from a v* tag) are built without it (design §15.1.1).
;
; Two-process structure (UAC plug-in): the outer process runs as the
; signed-in user and only waits; the inner, elevated process shows the UI and
; does all machine-wide work. Per-user work (autostart, desktop shortcut,
; launching the program, deleting user data) is called back into the outer
; process with UAC_AsUser_Call, so it lands in the real user's account even
; when another administrator account was used for elevation.
;
; Exit codes (§15.9): 0 success, 1 cancelled, 2 prerequisite failed or no
; administrator rights, 3 downgrade refused, 4 installation failed and was
; rolled back, 3010 success but a reboot is needed (uninstaller).

!ifndef VERSION | VERSION_NUM | PAYLOAD_DIR | OUTFILE | UAC_DIR | ICON | IPC_PROTOCOL_VERSION | INSTALLER_DIR
    !error "build with ci/package.ps1 (VERSION, VERSION_NUM, PAYLOAD_DIR, OUTFILE, UAC_DIR, ICON, IPC_PROTOCOL_VERSION and INSTALLER_DIR are required)"
!endif

!define APP_NAME "ios-screen-mirror"
!define APP_EXE "IOS-screen-mirror.exe"
!define APP_USER_MODEL_ID "IosScreenMirror.App"
!define /ifndef PUBLISHER "OBG-tech"
!define APP_KEY "Software\${APP_NAME}"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_NAME}"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"
!define EXIT_INSTALL_FAILED 4

Unicode true
ManifestDPIAware true
RequestExecutionLevel user ; required by the UAC plug-in
SetCompressor /SOLID lzma
Name "${APP_NAME}"
; The release name must end in "-setup.exe" (§15.1). Warning 9000 is about
; Windows' installer-detection shims for such names; they do not apply
; because the manifest declares requestedExecutionLevel.
!pragma warning disable 9000
OutFile "${OUTFILE}"
InstallDir "$PROGRAMFILES64\${APP_NAME}"
!ifdef DEV_BUILD
    BrandingText "${APP_NAME} ${VERSION} (development build)"
!else
    BrandingText "${APP_NAME} ${VERSION}"
!endif
ShowInstDetails show
ShowUninstDetails show

; Build-time path separator: the Windows makensis does not accept "/" in
; File / !include paths, the macOS / Linux one needs "/".
!ifdef NSIS_WIN32_MAKENSIS
    !define SEP "\"
!else
    !define SEP "/"
!endif

; Installer log, development packages only (see DEV_BUILD above): appends one
; line per call to %TEMP%\ios-screen-mirror-setup.log. In release packages
; ${DEVLOG} compiles to nothing. Log steps, paths and exit codes only.
!ifdef DEV_BUILD
    !macro DEVLOG msg
        Push $R9
        FileOpen $R9 "$TEMP\${APP_NAME}-setup.log" a
        FileSeek $R9 0 END
        FileWrite $R9 "${msg}$\r$\n"
        FileClose $R9
        Pop $R9
    !macroend
!else
    !macro DEVLOG msg
    !macroend
!endif
!define DEVLOG "!insertmacro DEVLOG"

!addplugindir /x86-unicode "${UAC_DIR}${SEP}Plugins${SEP}x86-unicode"
!addincludedir "${UAC_DIR}"
!addincludedir "${INSTALLER_DIR}${SEP}include"
!addincludedir "${INSTALLER_DIR}${SEP}lang"

!include MUI2.nsh
!include LogicLib.nsh
!include FileFunc.nsh
!include WinVer.nsh
!include x64.nsh
!include nsDialogs.nsh
!include UAC.nsh
!include semver.nsh
!include shortcut.nsh
!include process.nsh

Var Mode           ; fresh | upgrade | repair | downgrade
Var OldVersion
Var OptAutostart
Var OptDesktop
Var OptLaunch
Var Purge
Var Rollback       ; bit mask of completed steps, see RollBack
Var ChkAutostart
Var ChkDesktop

; ---- pages -------------------------------------------------------------
!define MUI_ICON "${ICON}"
!define MUI_UNICON "${ICON}"
!define MUI_ABORTWARNING
; Cancel confirmed by the user: undo whatever was done (§15.6 step 6).
!define MUI_CUSTOMFUNCTION_ABORT OnUserAbort

!define MUI_PAGE_CUSTOMFUNCTION_PRE DirectoryPre
!insertmacro MUI_PAGE_DIRECTORY
Page custom OptionsPage OptionsLeave
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_TEXT "$(FinishRun)"
!define MUI_FINISHPAGE_RUN_FUNCTION FinishRun
!define MUI_PAGE_CUSTOMFUNCTION_SHOW FinishShow
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!define MUI_FINISHPAGE_TEXT "$(UnFinishText)"
!insertmacro MUI_UNPAGE_FINISH

; The first language is the fallback.
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "SimpChinese"
!include en-US.nsh
!include zh-CN.nsh

VIProductVersion "${VERSION_NUM}"
VIFileVersion "${VERSION_NUM}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "ProductName" "${APP_NAME}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "ProductVersion" "${VERSION}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "FileDescription" "${APP_NAME} setup"
VIAddVersionKey /LANG=${LANG_ENGLISH} "CompanyName" "${PUBLISHER}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "LegalCopyright" "Copyright (C) 2026 OBG-tech"

!insertmacro PROCESS_FUNCS ""
!insertmacro PROCESS_FUNCS "un."

; ---- shared init -----------------------------------------------------------

; Language (§15.5 / §8.4): /LANG=zh-CN|en-US, else the uninstaller uses the
; language recorded at install time ($0, may be empty), else Chinese UI ->
; Simplified Chinese, anything else -> English.
!macro SELECT_LANGUAGE
    ${GetParameters} $R0
    ClearErrors
    ${GetOptions} $R0 "/LANG=" $R1
    ${If} ${Errors}
        StrCpy $R1 $0
    ${EndIf}
    ${If} $R1 == "zh-CN"
        StrCpy $LANGUAGE ${LANG_SIMPCHINESE}
    ${ElseIf} $R1 == "en-US"
        StrCpy $LANGUAGE ${LANG_ENGLISH}
    ${Else}
        System::Call 'kernel32::GetUserDefaultUILanguage() i .r1'
        IntOp $1 $1 & 0x3FF
        ${If} $1 = 4 ; LANG_CHINESE
            StrCpy $LANGUAGE ${LANG_SIMPCHINESE}
        ${Else}
            StrCpy $LANGUAGE ${LANG_ENGLISH}
        ${EndIf}
    ${EndIf}
!macroend

; Start the elevated inner process (or carry on if already elevated). The
; outer process ends here with the inner process's exit code.
!macro ELEVATE
    uac_retry:
    !insertmacro UAC_RunElevated
    ${DEVLOG} "elevation: result=$0 outer=$1 exit=$2 elevated=$3"
    ${Switch} $0
    ${Case} 0
        ${If} $1 = 1
            SetErrorLevel $2
            Quit
        ${EndIf}
        ${IfThen} $3 <> 0 ${|} ${Break} ${|}
        ${If} $1 = 3
            MessageBox MB_YESNO|MB_ICONEXCLAMATION|MB_TOPMOST|MB_SETFOREGROUND "$(NeedAdminRetry)" /SD IDNO IDYES uac_retry
        ${EndIf}
        MessageBox MB_ICONSTOP|MB_TOPMOST|MB_SETFOREGROUND "$(NeedAdmin)" /SD IDOK
        SetErrorLevel 2
        Quit
    ${Case} 1223 ; elevation declined
        MessageBox MB_ICONSTOP|MB_TOPMOST|MB_SETFOREGROUND "$(NeedAdmin)" /SD IDOK
        SetErrorLevel 2
        Quit
    ${Default}
        MessageBox MB_ICONSTOP|MB_TOPMOST|MB_SETFOREGROUND "$(ElevateFailed)" /SD IDOK
        SetErrorLevel 2
        Quit
    ${EndSwitch}
    ; Already elevated (mode 2): the plug-in leaves its last error (1223) as
    ; the process exit code. Nothing has failed, so start from 0.
    SetErrorLevel 0
    SetShellVarContext all
    SetRegView 64
!macroend

; ---- installer -------------------------------------------------------------

Function .onInit
    StrCpy $0 ""
    ${DEVLOG} "setup ${VERSION}: $CMDLINE"
    !insertmacro SELECT_LANGUAGE

    ; Prerequisites (§15.6). Checked before elevation, nothing is changed.
    ${IfNot} ${RunningX64}
        MessageBox MB_ICONSTOP "$(PrereqX64)" /SD IDOK
        SetErrorLevel 2
        Quit
    ${EndIf}
    ${IfNot} ${AtLeastWin10}
    ${OrIfNot} ${AtLeastBuild} 17763
        MessageBox MB_ICONSTOP "$(PrereqWin10)" /SD IDOK
        SetErrorLevel 2
        Quit
    ${EndIf}
    ${IfNot} ${UAC_IsInnerInstance}
    ${AndIf} ${IsNativeARM64}
        MessageBox MB_OKCANCEL|MB_ICONEXCLAMATION "$(Arm64Warn)" /SD IDOK IDOK +3
        SetErrorLevel 1
        Quit
    ${EndIf}

    !insertmacro ELEVATE

    ; Installed version decides the scenario (§15.7).
    ReadRegStr $OldVersion HKLM "${APP_KEY}" "Version"
    ${If} $OldVersion == ""
        StrCpy $Mode "fresh"
    ${Else}
        ReadRegStr $1 HKLM "${APP_KEY}" "InstallDir"
        ${If} $1 != ""
            StrCpy $INSTDIR $1 ; keep the existing directory, /D is ignored
        ${EndIf}
        Push "${VERSION}"
        Push $OldVersion
        Call SemverCompare
        Pop $1
        ${If} $1 > 0
            StrCpy $Mode "upgrade"
        ${ElseIf} $1 = 0
            StrCpy $Mode "repair"
        ${Else}
            StrCpy $Mode "downgrade"
            ${GetParameters} $R0
            ClearErrors
            ${GetOptions} $R0 "/ALLOWDOWNGRADE" $R1
            ${If} ${Silent}
                ${If} ${Errors}
                    SetErrorLevel 3
                    Quit
                ${EndIf}
            ${Else}
                MessageBox MB_OKCANCEL|MB_ICONEXCLAMATION|MB_DEFBUTTON2 "$(DowngradeWarn)" IDOK +3
                SetErrorLevel 1
                Quit
            ${EndIf}
        ${EndIf}
    ${EndIf}

    ; Options: command line, else what the existing installation has, else
    ; the defaults (autostart off, no desktop shortcut, launch only when
    ; interactive).
    StrCpy $0 0
    StrCpy $1 0
    ${If} $Mode != "fresh"
        !insertmacro UAC_AsUser_Call Function ReadUserState ${UAC_SYNCREGISTERS}|${UAC_SYNCINSTDIR}
    ${EndIf}
    StrCpy $OptAutostart $0
    StrCpy $OptDesktop $1
    ${IfThen} ${Silent} ${|} StrCpy $OptLaunch 0 ${|}
    ${IfNotThen} ${Silent} ${|} StrCpy $OptLaunch 1 ${|}
    ${GetParameters} $R0
    ClearErrors
    ${GetOptions} $R0 "/AUTOSTART=" $R1
    ${IfNotThen} ${Errors} ${|} IntOp $OptAutostart $R1 + 0 ${|}
    ClearErrors
    ${GetOptions} $R0 "/DESKTOPSHORTCUT=" $R1
    ${IfNotThen} ${Errors} ${|} IntOp $OptDesktop $R1 + 0 ${|}
    ClearErrors
    ${GetOptions} $R0 "/LAUNCH=" $R1
    ${IfNotThen} ${Errors} ${|} IntOp $OptLaunch $R1 + 0 ${|}
    StrCpy $Rollback 0
FunctionEnd

; Runs as the signed-in user. Out: $0 = autostart entry exists,
; $1 = desktop shortcut exists.
Function ReadUserState
    SetShellVarContext current
    StrCpy $0 0
    StrCpy $1 0
    ReadRegStr $2 HKCU "${RUN_KEY}" "${APP_NAME}"
    ${IfThen} $2 != "" ${|} StrCpy $0 1 ${|}
    ${IfThen} ${FileExists} "$DESKTOP\${APP_NAME}.lnk" ${|} StrCpy $1 1 ${|}
    SetShellVarContext all
FunctionEnd

; Runs as the signed-in user. In: $0 = autostart, $1 = desktop shortcut,
; $2 = 1 when an existing installation is being updated (then unticked
; options are removed; a fresh install leaves foreign entries alone).
Function UserApply
    SetShellVarContext current
    SetRegView 64
    ${If} $0 = 1
        WriteRegStr HKCU "${RUN_KEY}" "${APP_NAME}" '"$INSTDIR\${APP_EXE}" --tray'
    ${ElseIf} $2 = 1
        DeleteRegValue HKCU "${RUN_KEY}" "${APP_NAME}"
    ${EndIf}
    ${If} $1 = 1
        Push "$DESKTOP\${APP_NAME}.lnk"
        Push "$INSTDIR\${APP_EXE}"
        Call CreateAppShortcut
    ${ElseIf} $2 = 1
        Delete "$DESKTOP\${APP_NAME}.lnk"
    ${EndIf}
    SetShellVarContext all
FunctionEnd

Function DirectoryPre
    ${IfThen} $Mode != "fresh" ${|} Abort ${|} ; keep the existing directory
FunctionEnd

Function OptionsPage
    !insertmacro MUI_HEADER_TEXT "$(OptTitle)" "$(OptSubtitle)"
    nsDialogs::Create 1018
    Pop $0
    ${NSD_CreateCheckbox} 0 0 100% 12u "$(OptAutostart)"
    Pop $ChkAutostart
    ${IfThen} $OptAutostart = 1 ${|} ${NSD_Check} $ChkAutostart ${|}
    ${NSD_CreateCheckbox} 0 18u 100% 12u "$(OptDesktop)"
    Pop $ChkDesktop
    ${IfThen} $OptDesktop = 1 ${|} ${NSD_Check} $ChkDesktop ${|}
    nsDialogs::Show
FunctionEnd

Function OptionsLeave
    ${NSD_GetState} $ChkAutostart $OptAutostart
    ${NSD_GetState} $ChkDesktop $OptDesktop
FunctionEnd

Function FinishShow
    ${If} $OptLaunch = 0
        SendMessage $mui.FinishPage.Run ${BM_SETCHECK} ${BST_UNCHECKED} 0
    ${EndIf}
FunctionEnd

; Start the program as the signed-in user, never elevated (§15.6 step 5).
Function FinishRun
    !insertmacro UAC_AsUser_ExecShell "" "$INSTDIR\${APP_EXE}" "" "$INSTDIR" ""
FunctionEnd

; Undo the steps recorded in $Rollback in reverse order (§15.6 step 6),
; shared by a failed step and a cancel. Bits: 1 files copied, 2 registry
; written, 4 start menu shortcut, 8 firewall rules, 16 old files moved to
; .backup\. With no bit set nothing has changed yet; in particular the files
; of an existing installation must then stay where they are.
Function RollBack
    ${IfThen} $Rollback = 0 ${|} Return ${|}
    ${DEVLOG} "rolling back: mode=$Mode steps=$Rollback"
    DetailPrint "$(RollingBack)"
    ${If} $Mode == "fresh"
        ${If} $Rollback & 8
            ExecWait '"$INSTDIR\${APP_EXE}" --firewall remove' $0
        ${EndIf}
        ${If} $Rollback & 4
            Delete "$SMPROGRAMS\${APP_NAME}.lnk"
        ${EndIf}
        ${If} $Rollback & 2
            DeleteRegKey HKLM "${UNINST_KEY}"
            DeleteRegKey HKLM "${APP_KEY}"
        ${EndIf}
    ${EndIf}
    ; New files out, old files (if any) back.
    Delete "$INSTDIR\${APP_EXE}"
    Delete "$INSTDIR\uninstall.exe"
    RMDir /r "$INSTDIR\LICENSES"
    ${If} $Rollback & 16
        Rename "$INSTDIR\.backup\${APP_EXE}" "$INSTDIR\${APP_EXE}"
        Rename "$INSTDIR\.backup\uninstall.exe" "$INSTDIR\uninstall.exe"
        Rename "$INSTDIR\.backup\LICENSES" "$INSTDIR\LICENSES"
        RMDir /r "$INSTDIR\.backup"
        ${If} $Rollback & 2
            WriteRegStr HKLM "${APP_KEY}" "Version" $OldVersion
            WriteRegStr HKLM "${UNINST_KEY}" "DisplayVersion" $OldVersion
        ${EndIf}
        ${If} $Rollback & 8
            ExecWait '"$INSTDIR\${APP_EXE}" --firewall add' $0
        ${EndIf}
    ${Else}
        RMDir "$INSTDIR"
    ${EndIf}
    StrCpy $Rollback 0
FunctionEnd

; A step failed: roll back, exit code 4.
Function InstallFailed
    ${DEVLOG} "installation failed (mode=$Mode, steps=$Rollback)"
    Call RollBack
    MessageBox MB_ICONSTOP "$(InstallFailed)" /SD IDOK
    SetErrorLevel ${EXIT_INSTALL_FAILED}
    Quit
FunctionEnd

; The user cancelled (MUI_CUSTOMFUNCTION_ABORT, after the abort warning):
; roll back, exit code 1. NSIS disables Cancel while the install section
; runs, so today this only matters before any step; it keeps cancel and
; failure on one undo path if that ever changes.
Function OnUserAbort
    Call RollBack
    SetErrorLevel 1
FunctionEnd

Section "-Install"
    ; Disk space for the payload plus 1 MB.
    SectionGetSize 0 $0
    IntOp $0 $0 + 1024
    ${GetRoot} "$INSTDIR" $1
    ClearErrors
    ${DriveSpace} "$1\" "/D=F /S=K" $2
    ${IfNot} ${Errors}
    ${AndIf} $2 < $0
        MessageBox MB_ICONSTOP "$(DiskSpace)" /SD IDOK
        SetErrorLevel 2
        Quit
    ${EndIf}

    Call StopRunningApp

    ; Upgrade / repair / downgrade: move the old files aside first (§15.7).
    ${If} $Mode != "fresh"
        RMDir /r "$INSTDIR\.backup"
        ClearErrors
        CreateDirectory "$INSTDIR\.backup"
        ${If} ${FileExists} "$INSTDIR\${APP_EXE}"
            Rename "$INSTDIR\${APP_EXE}" "$INSTDIR\.backup\${APP_EXE}"
        ${EndIf}
        ${If} ${FileExists} "$INSTDIR\uninstall.exe"
            Rename "$INSTDIR\uninstall.exe" "$INSTDIR\.backup\uninstall.exe"
        ${EndIf}
        ${If} ${FileExists} "$INSTDIR\LICENSES\*.*"
            Rename "$INSTDIR\LICENSES" "$INSTDIR\.backup\LICENSES"
        ${EndIf}
        IntOp $Rollback $Rollback | 16
        ${IfThen} ${Errors} ${|} Call InstallFailed ${|}
    ${EndIf}

    ; 1. Program files.
    ClearErrors
    SetOverwrite on
    SetOutPath "$INSTDIR"
    File "/oname=${APP_EXE}" "${PAYLOAD_DIR}${SEP}${APP_EXE}"
    SetOutPath "$INSTDIR\LICENSES"
    File "${PAYLOAD_DIR}${SEP}LICENSES${SEP}*.txt"
    SetOutPath "$INSTDIR"
    WriteUninstaller "$INSTDIR\uninstall.exe"
    IntOp $Rollback $Rollback | 1
    ${IfThen} ${Errors} ${|} Call InstallFailed ${|}

    ; 2. Registry, 64-bit view (§15.6).
    ClearErrors
    WriteRegStr HKLM "${APP_KEY}" "InstallDir" "$INSTDIR"
    WriteRegStr HKLM "${APP_KEY}" "Version" "${VERSION}"
    ${If} $LANGUAGE = ${LANG_SIMPCHINESE}
        WriteRegStr HKLM "${APP_KEY}" "InstallerLanguage" "zh-CN"
    ${Else}
        WriteRegStr HKLM "${APP_KEY}" "InstallerLanguage" "en-US"
    ${EndIf}
    WriteRegStr HKLM "${UNINST_KEY}" "DisplayName" "${APP_NAME}"
    WriteRegStr HKLM "${UNINST_KEY}" "DisplayVersion" "${VERSION}"
    WriteRegStr HKLM "${UNINST_KEY}" "Publisher" "${PUBLISHER}"
    WriteRegStr HKLM "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\${APP_EXE},0"
    WriteRegStr HKLM "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
    WriteRegStr HKLM "${UNINST_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
    WriteRegStr HKLM "${UNINST_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
    ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
    WriteRegDWORD HKLM "${UNINST_KEY}" "EstimatedSize" $0
    WriteRegDWORD HKLM "${UNINST_KEY}" "NoModify" 1
    WriteRegDWORD HKLM "${UNINST_KEY}" "NoRepair" 1
    IntOp $Rollback $Rollback | 2
    ${IfThen} ${Errors} ${|} Call InstallFailed ${|}

    ; 3. Start menu shortcut for all users, with the AppUserModelID.
    ClearErrors
    Push "$SMPROGRAMS\${APP_NAME}.lnk"
    Push "$INSTDIR\${APP_EXE}"
    Call CreateAppShortcut
    IntOp $Rollback $Rollback | 4
    ${IfThen} ${Errors} ${|} Call InstallFailed ${|}

    ; 4. Firewall rules (rebuilt on every install: the path may have changed).
    ; A failure is reported but does not undo the installation: the program
    ; shows the missing rules and can add them itself (§4.2).
    DetailPrint "$(AddingFirewall)"
    ExecWait '"$INSTDIR\${APP_EXE}" --firewall add' $0
    ${DEVLOG} "firewall add: exit=$0"
    ${If} $0 = 0
        IntOp $Rollback $Rollback | 8
    ${Else}
        MessageBox MB_ICONEXCLAMATION "$(FirewallFailed)" /SD IDOK
    ${EndIf}

    ; 5. Per-user options, in the signed-in user's account.
    StrCpy $0 $OptAutostart
    StrCpy $1 $OptDesktop
    StrCpy $2 0
    ${IfThen} $Mode != "fresh" ${|} StrCpy $2 1 ${|}
    !insertmacro UAC_AsUser_Call Function UserApply ${UAC_SYNCREGISTERS}|${UAC_SYNCINSTDIR}
    ${DEVLOG} "per-user options applied"

    ; Done: the backup is no longer needed and there is nothing to undo.
    RMDir /r "$INSTDIR\.backup"
    StrCpy $Rollback 0

    ${If} ${Silent}
    ${AndIf} $OptLaunch = 1
        Call FinishRun
    ${EndIf}
    ${DEVLOG} "installed ${VERSION} ($Mode) in $INSTDIR"
SectionEnd

; ---- uninstaller -------------------------------------------------------------

Function un.onInit
    SetRegView 64
    ReadRegStr $0 HKLM "${APP_KEY}" "InstallerLanguage"
    !insertmacro SELECT_LANGUAGE
    ${DEVLOG} "uninstall ${VERSION}: $CMDLINE"
    !insertmacro ELEVATE
    StrCpy $Purge 0
    ${GetParameters} $R0
    ClearErrors
    ${GetOptions} $R0 "/PURGE" $R1
    ${IfNotThen} ${Errors} ${|} StrCpy $Purge 1 ${|}
FunctionEnd

; Runs as the signed-in user. In: $0 = 1 to delete the user's data too.
Function un.UserRemove
    SetShellVarContext current
    SetRegView 64
    DeleteRegValue HKCU "${RUN_KEY}" "${APP_NAME}"
    Delete "$DESKTOP\${APP_NAME}.lnk"
    ${If} $0 = 1
        RMDir /r "$APPDATA\${APP_NAME}"
        RMDir /r "$LOCALAPPDATA\${APP_NAME}"
    ${EndIf}
    SetShellVarContext all
FunctionEnd

Section "Uninstall"
    ${IfNot} ${Silent}
    ${AndIf} $Purge = 0
        MessageBox MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2 "$(UnPurgeAsk)" IDNO +2
        StrCpy $Purge 1
    ${EndIf}

    Call un.StopRunningApp

    ; Firewall rules of the whole group, also those a portable copy added
    ; (§15.8); must run before the exe is deleted.
    ${If} ${FileExists} "$INSTDIR\${APP_EXE}"
        DetailPrint "$(RemovingFirewall)"
        ExecWait '"$INSTDIR\${APP_EXE}" --firewall remove' $0
        ${DEVLOG} "firewall remove: exit=$0"
    ${EndIf}

    Delete /REBOOTOK "$INSTDIR\${APP_EXE}"
    RMDir /r /REBOOTOK "$INSTDIR\LICENSES"
    RMDir /r /REBOOTOK "$INSTDIR\.backup"
    Delete /REBOOTOK "$INSTDIR\uninstall.exe"
    RMDir /REBOOTOK "$INSTDIR"

    Delete "$SMPROGRAMS\${APP_NAME}.lnk"
    DeleteRegKey HKLM "${UNINST_KEY}"
    DeleteRegKey HKLM "${APP_KEY}"

    ; Per-user part: user data goes last, after the firewall helper above
    ; has written its log.
    StrCpy $0 $Purge
    !insertmacro UAC_AsUser_Call Function un.UserRemove ${UAC_SYNCREGISTERS}

    ${If} ${RebootFlag}
        SetErrorLevel 3010
    ${EndIf}
    ${DEVLOG} "uninstalled from $INSTDIR (purge=$Purge)"
SectionEnd
