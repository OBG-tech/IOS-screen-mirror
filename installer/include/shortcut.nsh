; Shortcuts carrying the program's AppUserModelID (design §8.3, §15.6), so
; that its notifications and taskbar entries are grouped under the shortcut.
; NSIS has no built-in for System.AppUserModel.ID; it is set through
; IShellLinkW -> IPersistFile / IPropertyStore with the System plug-in.
;
;   Push "<lnk path>"
;   Push "<target exe>"
;   Call CreateAppShortcut
;
; Sets the error flag when the shortcut or its AppUserModelID could not be
; written, so callers can check ${Errors} (the installer then rolls back).

!include LogicLib.nsh

!define /ifndef CLSID_ShellLink "{00021401-0000-0000-C000-000000000046}"
!define /ifndef IID_IShellLinkW "{000214F9-0000-0000-C000-000000000046}"
!define /ifndef IID_IPersistFile "{0000010b-0000-0000-C000-000000000046}"
!define /ifndef IID_IPropertyStore "{886D8EEB-8CF2-4446-8D02-CDBA1DBDCF99}"
; PKEY_AppUserModel_ID = {9F4C2855-9F79-4B39-A8D0-E1D42DE1D5F3}, 5
!define /ifndef FMTID_AppUserModel "{9F4C2855-9F79-4B39-A8D0-E1D42DE1D5F3}"
!define /ifndef VT_LPWSTR 31

Function CreateAppShortcut
    Exch $1 ; target
    Exch
    Exch $0 ; lnk
    Push $2
    Push $3
    Push $4
    Push $5
    Push $6
    Push $7
    Push $8
    Push $9

    StrCpy $9 0 ; 1 once IPersistFile::Save succeeded
    CreateShortcut "$0" "$1" "" "$1" 0 SW_SHOWNORMAL "" "$(ShortcutDesc)"

    System::Call 'ole32::CoCreateInstance(g "${CLSID_ShellLink}", p 0, i 1, g "${IID_IShellLinkW}", *p 0 r2) i .r3'
    ${TRACE} "shortcut cocreate hr=$3 p=$2"
    ${If} $3 = 0
        System::Call '$2->0(g "${IID_IPersistFile}", *p 0 r4) i .r3' ; QueryInterface
        ${If} $3 = 0
            System::Call '$4->5(w r0, i 2) i .r3' ; IPersistFile::Load(STGM_READWRITE)
            ${TRACE} "shortcut load hr=$3"
            ${If} $3 = 0
                System::Call '$2->0(g "${IID_IPropertyStore}", *p 0 r5) i .r3'
                ${If} $3 = 0
                    ; PROPERTYKEY and a VT_LPWSTR PROPVARIANT (16 bytes on x86).
                    System::Call '*(g "${FMTID_AppUserModel}", i 5) p .r6'
                    System::Call '*(&w64 "${APP_USER_MODEL_ID}") p .r7'
                    System::Call '*(&i2 ${VT_LPWSTR}, &i2 0, &i2 0, &i2 0, p r7, i 0) p .r3'
                    System::Call '$5->6(p r6, p r3) i .r8' ; IPropertyStore::SetValue
                    ${TRACE} "shortcut setvalue hr=$8"
                    ${If} $8 = 0
                        System::Call '$5->7() i .r8' ; Commit
                    ${EndIf}
                    System::Free $3
                    System::Free $7
                    System::Free $6
                    System::Call '$5->2()' ; Release
                    ${If} $8 = 0
                        System::Call '$4->6(p 0, i 1) i .r3' ; IPersistFile::Save(NULL, TRUE)
                        ${IfThen} $3 = 0 ${|} StrCpy $9 1 ${|}
                    ${EndIf}
                ${EndIf}
            ${EndIf}
            System::Call '$4->2()'
        ${EndIf}
        System::Call '$2->2()'
    ${EndIf}

    ; Any failing HRESULT along the way leaves $9 at 0.
    ${IfThen} $9 = 0 ${|} SetErrors ${|}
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
