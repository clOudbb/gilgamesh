Unicode true
AllowSkipFiles off
!include "${CLEANUP}"
RequestExecutionLevel user
SetCompressor /SOLID lzma
Name "Gilgamesh"
OutFile "${OUTPUT}"
InstallDir "$LOCALAPPDATA\Programs\Gilgamesh"
!define UNINSTALL "Software\Microsoft\Windows\CurrentVersion\Uninstall\Gilgamesh"
!include "LogicLib.nsh"
!include "WordFunc.nsh"
!include "FileFunc.nsh"

Page instfiles
UninstPage uninstConfirm
UninstPage instfiles

; Never close an existing app instance from the installer. WinSparkle requests
; a graceful quit, which can take a moment after the installer is started.
!macro RequireClosed
    StrCpy $0 0
    ${DoWhile} ${FileExists} "$INSTDIR\current\Gilgamesh.exe"
        System::Call 'kernel32::CreateFileW(w "$INSTDIR\current\Gilgamesh.exe", i 0x80000000, i 0, p 0, i 3, i 0, p 0) p.r1'
        ${If} $1 P<> -1
            System::Call 'kernel32::CloseHandle(p r1)'
            ${ExitDo}
        ${EndIf}
        Sleep 250
        IntOp $0 $0 + 1
        ${If} $0 >= 24
            MessageBox MB_OK|MB_ICONEXCLAMATION "Close Gilgamesh before continuing." /SD IDOK
            Abort
        ${EndIf}
    ${Loop}
!macroend

Section "Gilgamesh"
    SetShellVarContext current
    StrCpy $INSTDIR "$LOCALAPPDATA\Programs\Gilgamesh"
    ReadRegStr $0 HKCU "${UNINSTALL}" "DisplayVersion"
    ${VersionCompare} "$0" "${VERSION}" $1
    ${If} $1 == 1
        MessageBox MB_OK|MB_ICONSTOP "A newer version of Gilgamesh is already installed." /SD IDOK
        Abort
    ${EndIf}
    !insertmacro RequireClosed
    ; Stage beside current so an extraction error never overwrites a working app.
    ClearErrors
    CreateDirectory "$INSTDIR"
    IfErrors failed
    GetTempFileName $2 "$INSTDIR"
    IfErrors failed
    Delete "$2"
    IfErrors failed
    SetOutPath "$2"
    IfErrors failed
    File /r "${PAYLOAD}\*"
    IfErrors failed
    WriteUninstaller "$2\Uninstall.exe"
    IfErrors failed
    SetOutPath "$INSTDIR"
    !insertmacro RequireClosed
    StrCpy $3 ""
    ClearErrors
    IfFileExists "$INSTDIR\current\Gilgamesh.exe" 0 activate
    IfFileExists "$INSTDIR\current\Uninstall.exe" 0 failed
    IfFileExists "$2.old" failed
    Rename "$INSTDIR\current" "$2.old"
    IfErrors failed
    StrCpy $3 "previous"
activate:
    ClearErrors
    Rename "$2" "$INSTDIR\current"
    IfErrors 0 success
    ${If} $3 == "previous"
        Rename "$2.old" "$INSTDIR\current"
    ${EndIf}
failed:
    MessageBox MB_OK|MB_ICONSTOP "Could not replace Gilgamesh. Close the app and try again." /SD IDOK
    Abort
success:
    ; Only the previous uninstaller knows which files belonged to its version.
    ${If} $3 == "previous"
        ClearErrors
        ExecWait '"$2.old\Uninstall.exe" /S /UPGRADE _?=$2.old' $4
        ${If} ${Errors}
        ${OrIf} $4 != 0
            MessageBox MB_OK|MB_ICONEXCLAMATION "The old version was retained in $2.old" /SD IDOK
        ${Else}
            Delete "$2.old\Uninstall.exe"
            RMDir "$2.old"
        ${EndIf}
    ${EndIf}
    SetOutPath "$INSTDIR\current"
    CreateShortcut "$SMPROGRAMS\Gilgamesh.lnk" "$INSTDIR\current\Gilgamesh.exe"
    WriteRegStr HKCU "${UNINSTALL}" "DisplayName" "Gilgamesh"
    WriteRegStr HKCU "${UNINSTALL}" "DisplayVersion" "${VERSION}"
    WriteRegStr HKCU "${UNINSTALL}" "UninstallString" '"$INSTDIR\current\Uninstall.exe"'
    WriteRegStr HKCU "${UNINSTALL}" "DisplayIcon" "$INSTDIR\current\Gilgamesh.exe"
SectionEnd

Section "Uninstall"
    SetShellVarContext current
    ${GetParameters} $0
    ClearErrors
    ${GetOptions} $0 "/UPGRADE" $1
    ${If} ${Errors}
        StrCpy $2 "$INSTDIR"
        StrCpy $INSTDIR "$LOCALAPPDATA\Programs\Gilgamesh"
        !insertmacro RequireClosed
        StrCpy $INSTDIR "$2"
        Delete "$SMPROGRAMS\Gilgamesh.lnk"
        DeleteRegKey HKCU "${UNINSTALL}"
        Delete "$INSTDIR\Uninstall.exe"
    ${EndIf}
    !insertmacro RemoveApp "$INSTDIR"
SectionEnd
