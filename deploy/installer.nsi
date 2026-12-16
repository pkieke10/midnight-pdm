; Midnight PDM — NSIS installer (per-user, no admin required)
; Built by .github/workflows/release.yml on windows-latest.

!include "MUI2.nsh"
!include "LogicLib.nsh"

Name "Midnight PDM"
OutFile "MidnightPDM-Setup-${VERSION}.exe"
InstallDir "$LOCALAPPDATA\Programs\MidnightPDM"
InstallDirRegKey HKCU "Software\MidnightPDM" "InstallDir"
RequestExecutionLevel user
SetCompressor /SOLID lzma

!define MUI_ABORTWARNING
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Section "Midnight PDM" SecMain
    SetOutPath "$INSTDIR"
    WriteUninstaller "$INSTDIR\uninstall.exe"
    File "binaries\pdm-server.exe"
    File "binaries\pdm-daemon.exe"
    File "binaries\pdm-cli.exe"
    File "binaries\pdm-ui.exe"

    ; autostart daemon at logon (HKCU — no admin needed)
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Run" \
        "MidnightPDMDaemon" '"$INSTDIR\pdm-daemon.exe"'

    ; install dir record + uninstall entry
    WriteRegStr HKCU "Software\MidnightPDM" "InstallDir" "$INSTDIR"
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\MidnightPDM" \
        "DisplayName" "Midnight PDM"
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\MidnightPDM" \
        "UninstallString" '"$INSTDIR\uninstall.exe"'
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\MidnightPDM" \
        "DisplayIcon" "$INSTDIR\pdm-ui.exe"

    ; desktop shortcut
    CreateShortcut "$DESKTOP\Midnight PDM.lnk" "$INSTDIR\pdm-ui.exe" "" "$INSTDIR\pdm-ui.exe"

    ; start menu shortcut
    CreateDirectory "$SMPROGRAMS\Midnight PDM"
    CreateShortcut "$SMPROGRAMS\Midnight PDM\Midnight PDM.lnk" "$INSTDIR\pdm-ui.exe"
    CreateShortcut "$SMPROGRAMS\Midnight PDM\Uninstall.lnk" "$INSTDIR\uninstall.exe"
SectionEnd

Section "Uninstall"
    Delete "$DESKTOP\Midnight PDM.lnk"
    RMDir /r "$SMPROGRAMS\Midnight PDM"
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "MidnightPDMDaemon"
    DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\MidnightPDM"
    DeleteRegKey HKCU "Software\MidnightPDM"
    RMDir /r "$INSTDIR"
SectionEnd
