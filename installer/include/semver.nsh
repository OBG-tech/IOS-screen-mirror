; SemVer 2.0.0 precedence for the upgrade / repair / downgrade decision
; (design §15.7). Build metadata ("+...") is ignored, a version without a
; pre-release is newer than the same version with one (0.0.1 > 0.0.1-ci.42),
; and pre-release identifiers compare numerically when both are numbers,
; otherwise by ordinal string order; numbers sort before text.
;
;   Push "<a>"
;   Push "<b>"
;   Call SemverCompare
;   Pop $0        ; 1 if a > b, 0 if equal, -1 if a < b

!include LogicLib.nsh

; Split $R0 at the first $R1: before -> $R2, after -> $R3, found -> $R4 (0/1).
Function SemverSplit
    Push $R5
    Push $R6
    Push $R7
    StrCpy $R4 0
    StrCpy $R2 $R0
    StrCpy $R3 ""
    StrLen $R6 $R0
    StrCpy $R5 0
    ${While} $R5 < $R6
        StrCpy $R7 $R0 1 $R5
        ${If} $R7 == $R1
            StrCpy $R2 $R0 $R5
            IntOp $R5 $R5 + 1
            StrCpy $R3 $R0 "" $R5
            StrCpy $R4 1
            ${Break}
        ${EndIf}
        IntOp $R5 $R5 + 1
    ${EndWhile}
    Pop $R7
    Pop $R6
    Pop $R5
FunctionEnd

; Compare one dotted list ($R8 vs $R9). Numeric mode ($8 = 1, core version):
; every field is a number, missing fields count as 0. Pre-release mode
; ($8 = 0): SemVer identifier rules. Result in $9.
Function SemverCompareList
    StrCpy $9 0
    ${Do}
        ${If} $R8 == ""
        ${AndIf} $R9 == ""
            ${Break}
        ${EndIf}
        ${If} $8 = 0
            ; Pre-release: a shorter list of equal identifiers sorts first.
            ${If} $R8 == ""
                StrCpy $9 -1
                ${Break}
            ${ElseIf} $R9 == ""
                StrCpy $9 1
                ${Break}
            ${EndIf}
        ${EndIf}
        StrCpy $R0 $R8
        StrCpy $R1 "."
        Call SemverSplit
        StrCpy $6 $R2
        StrCpy $R8 $R3
        StrCpy $R0 $R9
        Call SemverSplit
        StrCpy $7 $R2
        StrCpy $R9 $R3
        ; A field is numeric when it survives a round trip through IntOp.
        IntOp $4 $6 + 0
        IntOp $5 $7 + 0
        ${If} $8 = 1
            ; Core version: every field is a number, a missing one is 0.
            StrCpy $6 $4
            StrCpy $7 $5
        ${EndIf}
        ${If} "$4" == "$6"
        ${AndIf} "$5" == "$7"
            ${If} $4 > $5
                StrCpy $9 1
                ${Break}
            ${ElseIf} $4 < $5
                StrCpy $9 -1
                ${Break}
            ${EndIf}
        ${ElseIf} "$4" == "$6"
            StrCpy $9 -1 ; number < text
            ${Break}
        ${ElseIf} "$5" == "$7"
            StrCpy $9 1
            ${Break}
        ${Else}
            ; 1 = less, 2 = equal, 3 = greater (ordinal, case-sensitive).
            System::Call 'kernel32::CompareStringOrdinal(w r6, i -1, w r7, i -1, i 0) i .r4'
            ${If} $4 = 1
                StrCpy $9 -1
                ${Break}
            ${ElseIf} $4 = 3
                StrCpy $9 1
                ${Break}
            ${EndIf}
        ${EndIf}
    ${Loop}
FunctionEnd

Function SemverCompare
    Exch $1 ; b
    Exch
    Exch $0 ; a
    Push $2
    Push $3
    Push $4
    Push $5
    Push $6
    Push $7
    Push $8
    Push $9
    Push $R0
    Push $R1
    Push $R2
    Push $R3
    Push $R4
    Push $R8
    Push $R9

    ; Drop build metadata.
    StrCpy $R1 "+"
    StrCpy $R0 $0
    Call SemverSplit
    StrCpy $0 $R2
    StrCpy $R0 $1
    Call SemverSplit
    StrCpy $1 $R2

    ; core -> $2 / $R8, pre-release -> $3 / $R9 (empty when absent)
    StrCpy $R1 "-"
    StrCpy $R0 $0
    Call SemverSplit
    StrCpy $2 $R2
    StrCpy $3 $R3
    StrCpy $R0 $1
    Call SemverSplit
    StrCpy $R8 $2
    StrCpy $R9 $R2
    StrCpy $2 $R3 ; b's pre-release

    StrCpy $8 1
    Call SemverCompareList
    ${If} $9 = 0
        ${If} $3 == ""
        ${AndIf} $2 != ""
            StrCpy $9 1
        ${ElseIf} $3 != ""
        ${AndIf} $2 == ""
            StrCpy $9 -1
        ${ElseIf} $3 != ""
            StrCpy $R8 $3
            StrCpy $R9 $2
            StrCpy $8 0
            Call SemverCompareList
        ${EndIf}
    ${EndIf}
    StrCpy $0 $9

    Pop $R9
    Pop $R8
    Pop $R4
    Pop $R3
    Pop $R2
    Pop $R1
    Pop $R0
    Pop $9
    Pop $8
    Pop $7
    Pop $6
    Pop $5
    Pop $4
    Pop $3
    Pop $2
    Pop $1
    Exch $0
FunctionEnd
