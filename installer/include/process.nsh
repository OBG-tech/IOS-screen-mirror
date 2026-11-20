; Closing a running ios-screen-mirror before files are replaced or removed
; (design §15.7): ask it politely over its IPC pipe, wait up to 5 s, then
; terminate whatever still runs from the install directory (other users'
; sessions included; only the elevated process can do that).
;
; Inserted twice, for the installer and for the uninstaller:
;   !insertmacro PROCESS_FUNCS ""
;   !insertmacro PROCESS_FUNCS "un."
;
; Needs: ${APP_NAME}, ${APP_EXE}, ${IPC_PROTOCOL_VERSION}, LogicLib, UAC.nsh.

!macro PROCESS_FUNCS un

; Send one IPC message: 4-byte little-endian length + UTF-8 JSON (§8.5).
; In: $8 = pipe handle, $0 = JSON (ASCII). Out: $0 = 1 on success.
Function ${un}IpcWrite
    Push $1
    Push $2
    Push $3
    StrLen $1 $0
    System::Call '*(i r1, &m${NSIS_MAX_STRLEN} r0) p .r2'
    IntOp $1 $1 + 4
    System::Call 'kernel32::WriteFile(p r8, p r2, i r1, *i 0 .r3, p 0) i .r0'
    ${If} $0 <> 0
    ${AndIf} $3 = $1
        StrCpy $0 1
    ${Else}
        StrCpy $0 0
    ${EndIf}
    System::Free $2
    Pop $3
    Pop $2
    Pop $1
FunctionEnd

; Read and discard one IPC message. In: $8 = pipe handle. Out: $0 = 1 on success.
Function ${un}IpcRead
    Push $1
    Push $2
    Push $3
    Push $4
    System::Alloc 4096
    Pop $2
    ; Length prefix, then the body in as many reads as it takes.
    StrCpy $4 0
    System::Call 'kernel32::ReadFile(p r8, p r2, i 4, *i 0 .r3, p 0) i .r0'
    ${If} $0 <> 0
    ${AndIf} $3 = 4
        System::Call '*$2(i .r1)'
        ${If} $1 > 0
        ${AndIf} $1 <= 1048576
            StrCpy $4 1
            ${DoWhile} $1 > 0
                IntOp $0 $1 & 0xFFF ; at most 4095 bytes per read
                ${If} $1 >= 4096
                    StrCpy $0 4096
                ${EndIf}
                System::Call 'kernel32::ReadFile(p r8, p r2, i r0, *i 0 .r3, p 0) i .r0'
                ${If} $0 = 0
                ${OrIf} $3 = 0
                    StrCpy $4 0
                    ${Break}
                ${EndIf}
                IntOp $1 $1 - $3
            ${Loop}
        ${EndIf}
    ${EndIf}
    StrCpy $0 $4
    System::Free $2
    Pop $4
    Pop $3
    Pop $2
    Pop $1
FunctionEnd

; Runs in the interactive user's process (UAC_AsUser_Call): the pipe is named
; after, and restricted to, that user's SID. Does nothing if the program is
; not running for this user.
Function ${un}IpcShutdown
    Push $0
    Push $1
    Push $2
    Push $3
    Push $4
    Push $5
    Push $6
    Push $7
    Push $8
    Push $9

    ; Current user's SID as a string.
    StrCpy $6 ""
    System::Call 'kernel32::GetCurrentProcess() p .r0'
    System::Call 'advapi32::OpenProcessToken(p r0, i 8, *p 0 .r1) i .r0' ; TOKEN_QUERY
    ${If} $0 <> 0
        System::Call 'advapi32::GetTokenInformation(p r1, i 1, p 0, i 0, *i 0 .r2)' ; TokenUser
        ${If} $2 > 0
            System::Alloc $2
            Pop $3
            System::Call 'advapi32::GetTokenInformation(p r1, i 1, p r3, i r2, *i 0 .r2) i .r0'
            ${If} $0 <> 0
                System::Call '*$3(p .r4)' ; TOKEN_USER.User.Sid
                System::Call 'advapi32::ConvertSidToStringSidW(p r4, *p 0 .r5) i .r0'
                ${If} $0 <> 0
                    ; Not '*$5(&w...)': that copies the full width and can
                    ; read past the end of the small LocalAlloc block.
                    System::Call 'kernel32::lstrcpynW(w .r6, p r5, i ${NSIS_MAX_STRLEN})'
                    System::Call 'kernel32::LocalFree(p r5)'
                ${EndIf}
            ${EndIf}
            System::Free $3
        ${EndIf}
        System::Call 'kernel32::CloseHandle(p r1)'
    ${EndIf}

    ${If} $6 != ""
        StrCpy $7 "\\.\pipe\${APP_NAME}-$6"
        ; All pipe instances may be busy for a moment: retry a few times.
        StrCpy $9 0
        ${Do}
            System::Call 'kernel32::CreateFileW(w r7, i 0xC0000000, i 0, p 0, i 3, i 0, p 0) p .r8 ?e' ; GENERIC_READ|WRITE, OPEN_EXISTING
            Pop $0
            ${If} $8 P<> -1
            ${OrIf} $0 <> 231 ; ERROR_PIPE_BUSY
            ${OrIf} $9 >= 3
                ${Break}
            ${EndIf}
            System::Call 'kernel32::WaitNamedPipeW(w r7, i 2000)'
            IntOp $9 $9 + 1
        ${Loop}
        ${If} $8 P<> -1
            StrCpy $0 '{"type":"hello","protocol_version":${IPC_PROTOCOL_VERSION},"app_version":"installer"}'
            Call ${un}IpcWrite
            ${If} $0 = 1
                Call ${un}IpcRead
            ${EndIf}
            ${If} $0 = 1
                StrCpy $0 '{"type":"shutdown"}'
                Call ${un}IpcWrite
                ; The program may exit before its reply is written; either
                ; way the process check that follows decides.
                ${If} $0 = 1
                    Call ${un}IpcRead
                ${EndIf}
            ${EndIf}
            System::Call 'kernel32::CloseHandle(p r8)'
        ${EndIf}
    ${EndIf}

    Pop $9
    Pop $8
    Pop $7
    Pop $6
    Pop $5
    Pop $4
    Pop $3
    Pop $2
    Pop $1
    Pop $0
FunctionEnd

; Count (and with $R8 = 1, terminate) every process whose image is
; $INSTDIR\${APP_EXE}, in any session. Out: $R7 = number found.
Function ${un}AppProcesses
    Push $0
    Push $1
    Push $2
    Push $3
    Push $4
    Push $5
    Push $6
    Push $7
    Push $8
    Push $9
    StrCpy $R7 0
    System::Alloc 65536 ; room for 16384 process IDs
    Pop $1
    ${TRACE} "AppProcesses buf=$1"
    System::Call 'kernel32::K32EnumProcesses(p r1, i 65536, *i 0 .r2) i .r0'
    ${TRACE} "enum ret=$0 bytes=$2"
    ${If} $0 <> 0
        IntOp $2 $2 / 4
        ; Never walk past the buffer, whatever the call reported.
        ${IfThen} $2 > 16384 ${|} StrCpy $2 16384 ${|}
        StrCpy $3 0
        ${While} $3 < $2
            IntOp $4 $3 * 4
            IntPtrOp $6 $1 + $4
            System::Call '*$6(i .r5)'
            ; PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | SYNCHRONIZE
            System::Call 'kernel32::OpenProcess(i 0x101001, i 0, i r5) p .r7'
            ${If} $7 P<> 0
                System::Call 'kernel32::QueryFullProcessImageNameW(p r7, i 0, w .r9, *i ${NSIS_MAX_STRLEN} .r8) i .r0'
                ${If} $0 <> 0
                ${AndIf} $9 == "$INSTDIR\${APP_EXE}" ; case-insensitive
                    IntOp $R7 $R7 + 1
                    ${If} $R8 = 1
                        System::Call 'kernel32::TerminateProcess(p r7, i 1)'
                        System::Call 'kernel32::WaitForSingleObject(p r7, i 5000)'
                    ${EndIf}
                ${EndIf}
                System::Call 'kernel32::CloseHandle(p r7)'
            ${EndIf}
            IntOp $3 $3 + 1
        ${EndWhile}
    ${EndIf}
    System::Free $1
    Pop $9
    Pop $8
    Pop $7
    Pop $6
    Pop $5
    Pop $4
    Pop $3
    Pop $2
    Pop $1
    Pop $0
FunctionEnd

; Close the program (§15.7). Runs in the elevated process. If the user
; declines the forced close, quits with exit code 1 (cancelled); nothing has
; been changed at that point.
Function ${un}StopRunningApp
    Push $R7
    Push $R8
    Push $0
    StrCpy $R8 0
    Call ${un}AppProcesses
    ${If} $R7 > 0
        DetailPrint "$(Stopping)"
        !insertmacro UAC_AsUser_Call Function ${un}IpcShutdown ${UAC_SYNCINSTDIR}
        ; Up to 5 s for a clean exit.
        StrCpy $0 0
        ${DoWhile} $0 < 20
            Call ${un}AppProcesses
            ${IfThen} $R7 = 0 ${|} ${Break} ${|}
            Sleep 250
            IntOp $0 $0 + 1
        ${Loop}
        ${If} $R7 > 0
            MessageBox MB_OKCANCEL|MB_ICONEXCLAMATION "$(StillRunning)" /SD IDOK IDOK +3
            SetErrorLevel 1
            Quit
            StrCpy $R8 1
            Call ${un}AppProcesses
        ${EndIf}
    ${EndIf}
    Pop $0
    Pop $R8
    Pop $R7
FunctionEnd

!macroend
