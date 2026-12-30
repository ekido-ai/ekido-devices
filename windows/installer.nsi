!include "MUI2.nsh"

Name "Ekido"
OutFile "target\release\Ekido-Setup.exe"
InstallDir "$LOCALAPPDATA\Programs\Ekido"
RequestExecutionLevel user
SetCompressor /SOLID lzma

!define MUI_ICON "icons\icon.ico"
!define MUI_UNICON "icons\icon.ico"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Ekido"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\ekido-windows.exe"
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"

Section "Ekido"
  SetOutPath "$INSTDIR"
  File "target\release\ekido-windows.exe"
  File "target\release\ekido-engine.exe"
  WriteUninstaller "$INSTDIR\Uninstall.exe"

  CreateDirectory "$SMPROGRAMS\Ekido"
  CreateShortcut "$SMPROGRAMS\Ekido\Ekido.lnk" "$INSTDIR\ekido-windows.exe"
  CreateShortcut "$SMPROGRAMS\Ekido\Uninstall Ekido.lnk" "$INSTDIR\Uninstall.exe"
  CreateShortcut "$DESKTOP\Ekido.lnk" "$INSTDIR\ekido-windows.exe"

  WriteRegStr HKCU "${UNINST_KEY}" "DisplayName" "Ekido"
  WriteRegStr HKCU "${UNINST_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\ekido-windows.exe"
  WriteRegStr HKCU "${UNINST_KEY}" "Publisher" "Ekido"
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoRepair" 1
SectionEnd

Section "Uninstall"
  Delete "$DESKTOP\Ekido.lnk"
  Delete "$SMPROGRAMS\Ekido\Ekido.lnk"
  Delete "$SMPROGRAMS\Ekido\Uninstall Ekido.lnk"
  RMDir "$SMPROGRAMS\Ekido"
  Delete "$INSTDIR\ekido-windows.exe"
  Delete "$INSTDIR\ekido-engine.exe"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "${UNINST_KEY}"
SectionEnd
