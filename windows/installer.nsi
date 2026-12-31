!include "MUI2.nsh"

Name "Ekido"
OutFile "target\release\Ekido-Setup.exe"
InstallDir "$LOCALAPPDATA\Programs\Ekido"
RequestExecutionLevel user
SetCompressor /SOLID lzma

!define MUI_ICON "icons\icon.ico"
!define MUI_UNICON "icons\icon.ico"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Ekido"
!define MUI_UNCONFIRMPAGE_TEXT_TOP "Ekido will be removed from this folder. Downloaded kit files, models (~7 GB), and your bulk device identity (device.json and device-key.bin) in $LOCALAPPDATA\Ekido can be kept or removed on the next step. Your training wallet key in your user folder (.ekido\provider.key) is never removed."

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\ekido-windows.exe"
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"

!macro CheckNotRunning PREFIX
  ${PREFIX}retry_check:
    System::Call 'user32::FindWindowW(w "EkidoTray", p 0) p .r0'
    IntCmp $0 0 ${PREFIX}not_running
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION \
      "Ekido is still running beside the clock.$\r$\n$\r$\nRight-click its tray icon and choose Quit Ekido, then click Retry." \
      IDRETRY ${PREFIX}retry_check
    Abort
  ${PREFIX}not_running:
!macroend

Function .onInit
  !insertmacro CheckNotRunning ""
FunctionEnd

Function un.onInit
  !insertmacro CheckNotRunning "un_"
FunctionEnd

Section "Ekido"
  SetOutPath "$INSTDIR"
  File "target\release\ekido-windows.exe"
  File "target\release\ekido-engine.exe"
  CreateDirectory "$INSTDIR\fonts"
  File /oname=fonts\satoshi.ttf "assets\fonts\satoshi.ttf"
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
  Delete "$INSTDIR\fonts\satoshi.ttf"
  RMDir "$INSTDIR\fonts"
  Delete "$INSTDIR\ekido-windows.exe"
  Delete "$INSTDIR\ekido-engine.exe"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "${UNINST_KEY}"
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Ekido"
  DeleteRegKey HKCU "Software\Classes\ekido"

  IfSilent skip_data
  StrCmp "$LOCALAPPDATA" "" skip_data
  IfFileExists "$LOCALAPPDATA\Ekido\*.*" 0 skip_data
  MessageBox MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2 \
    "Also remove Ekido's downloaded kit, models, local settings, and bulk device identity (device.json and device-key.bin) in $LOCALAPPDATA\Ekido (about 7 GB)?$\r$\n$\r$\nYour training wallet key in your user folder (.ekido\provider.key) is kept safe and never removed." \
    IDYES remove_data IDNO skip_data
remove_data:
  RMDir /r "$LOCALAPPDATA\Ekido"
skip_data:
SectionEnd
