; The installer: for one person, with no administrator's rights. build.sh gives VERSION, PROGRAM and OUTPUT.
; Uninstalling removes only what is listed here: the data folder (%APPDATA%\Tyts RS) stays.
Unicode true
SetCompressor /SOLID lzma
RequestExecutionLevel user
ManifestDPIAware true

!include LogicLib.nsh
!include MUI2.nsh
!include WinVer.nsh
!include x64.nsh

!define NAME "Tyts RS"
; Always this folder: in one the person chose, a LICENSE of theirs would be written over and deleted.
; Set when the program starts, after "/D=" and "_?=" of the command line.
!define FOLDER "$LOCALAPPDATA\Programs\${NAME}"
!define UNINSTALL "Software\Microsoft\Windows\CurrentVersion\Uninstall\com.tyts.rs"

Name "${NAME}"
OutFile "${OUTPUT}"
BrandingText "${NAME} ${VERSION}"
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "${NAME}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "FileDescription" "${NAME}"
VIAddVersionKey "LegalCopyright" "MIT License"

!define MUI_ICON "tyts.ico"
!define MUI_UNICON "tyts.ico"
!define MUI_FINISHPAGE_RUN "$INSTDIR\tyts.exe"
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
; The first one stands for every other language of Windows.
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "Ukrainian"
!insertmacro MUI_LANGUAGE "Russian"

LangString TooOld ${LANG_ENGLISH} "Tyts needs 64-bit Windows 10 or 11."
LangString TooOld ${LANG_UKRAINIAN} "Для Тиць потрібна 64-бітна Windows 10 або 11."
LangString TooOld ${LANG_RUSSIAN} "Для Тиць нужна 64-битная Windows 10 или 11."
LangString Running ${LANG_ENGLISH} "Tyts is running. Quit it from its icon by the clock, then press Retry."
LangString Running ${LANG_UKRAINIAN} "Тиць працює. Вийдіть із нього через значок біля годинника й натисніть «Повторити»."
LangString Running ${LANG_RUSSIAN} "Тиць работает. Выйдите из него через значок у часов и нажмите «Повторить»."

; Windows lets nobody write to a program that runs. A silent run cannot ask, and stops.
!macro WAIT_UNTIL_CLOSED
  ${Do}
    ${IfNot} ${FileExists} "$INSTDIR\tyts.exe"
      ${ExitDo}
    ${EndIf}
    ClearErrors
    FileOpen $0 "$INSTDIR\tyts.exe" a
    ${IfNot} ${Errors}
      FileClose $0
      ${ExitDo}
    ${EndIf}
    ${If} ${Cmd} `MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(Running)" /SD IDCANCEL IDCANCEL`
      SetErrorLevel 2
      Abort
    ${EndIf}
  ${Loop}
!macroend

Function .onInit
  StrCpy $INSTDIR "${FOLDER}"
  ${IfNot} ${RunningX64}
  ${OrIfNot} ${AtLeastWin10}
    MessageBox MB_OK|MB_ICONSTOP "$(TooOld)" /SD IDOK
    SetErrorLevel 2
    Abort
  ${EndIf}
FunctionEnd

Function un.onInit
  StrCpy $INSTDIR "${FOLDER}"
FunctionEnd

Section
  !insertmacro WAIT_UNTIL_CLOSED
  SetOutPath "$INSTDIR"
  File "/oname=tyts.exe" "${PROGRAM}"
  File "tyts.ico"
  File "..\..\LICENSE"
  File "..\..\NOTICE"
  File "..\..\crates\tyts-app\assets\fonts\Inter-OFL.txt"
  File "..\..\crates\tyts-app\assets\fonts\JetBrainsMono-OFL.txt"
  SetOutPath "$INSTDIR\models"
  File "..\..\models\en-ru-uk.tzf"
  File "..\..\models\silero_vad.onnx"
  File "..\..\models\tinylid.bin"
  ; The shortcut starts Tyts in this folder.
  SetOutPath "$INSTDIR"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\${NAME}.lnk" "$INSTDIR\tyts.exe" "" "$INSTDIR\tyts.ico"

  WriteRegStr HKCU "${UNINSTALL}" "DisplayName" "${NAME}"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayIcon" "$INSTDIR\tyts.ico"
  WriteRegStr HKCU "${UNINSTALL}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL}" "NoRepair" 1
  SectionGetSize 0 $0
  WriteRegDWORD HKCU "${UNINSTALL}" "EstimatedSize" $0
SectionEnd

Section "Uninstall"
  !insertmacro WAIT_UNTIL_CLOSED
  Delete "$INSTDIR\tyts.exe"
  Delete "$INSTDIR\tyts.ico"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\NOTICE"
  Delete "$INSTDIR\Inter-OFL.txt"
  Delete "$INSTDIR\JetBrainsMono-OFL.txt"
  Delete "$INSTDIR\models\en-ru-uk.tzf"
  Delete "$INSTDIR\models\silero_vad.onnx"
  Delete "$INSTDIR\models\tinylid.bin"
  RMDir "$INSTDIR\models"
  Delete "$INSTDIR\uninstall.exe"
  ; Only when empty: what Tyts did not put there stays.
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\${NAME}.lnk"
  DeleteRegKey HKCU "${UNINSTALL}"
SectionEnd
