; The installer: for one person, with no administrator's rights. build.sh gives VERSION, PROGRAM and OUTPUT.
; Uninstalling removes only what is listed here: the data folder (%APPDATA%\Tyts RS) stays.
Unicode true
SetCompressor /SOLID lzma
RequestExecutionLevel user
ManifestDPIAware true

!include LogicLib.nsh
!include FileFunc.nsh
!include MUI2.nsh
!include WinVer.nsh
!include x64.nsh

!define NAME "Tyts RS"
; Always this folder: in one the person chose, a LICENSE of theirs would be written over and deleted.
; Set when the program starts, after "/D=" and "_?=" of the command line.
!define FOLDER "$LOCALAPPDATA\Programs\${NAME}"
!define AT_LOGIN "Software\Microsoft\Windows\CurrentVersion\Run"
; What the person switched off in the Task Manager.
!define AT_LOGIN_OFF "Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run"
!define UNINSTALL "Software\Microsoft\Windows\CurrentVersion\Uninstall\com.tyts.rs"

Var Updating
Var NewProgram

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
LangString Link ${LANG_ENGLISH} "This folder is a link to another one, so Tyts cannot be put there. Remove the link and start again:"
LangString Link ${LANG_UKRAINIAN} "Ця папка — посилання на іншу, тому Тиць туди не встановити. Приберіть посилання й запустіть знову:"
LangString Link ${LANG_RUSSIAN} "Эта папка — ссылка на другую, поэтому Тиць туда не установить. Уберите ссылку и запустите снова:"
LangString Unread ${LANG_ENGLISH} "Windows does not let this folder be read, so Tyts cannot be put there:"
LangString Unread ${LANG_UKRAINIAN} "Windows не дає прочитати цю папку, тому Тиць туди не встановити:"
LangString Unread ${LANG_RUSSIAN} "Windows не даёт прочитать эту папку, поэтому Тиць туда не установить:"

; Behind a link is a folder of somebody else's: nothing is written or deleted there.
; What is at PLACE, in $0: "own", also when nothing is there yet, "link", or "unknown" when Windows
; does not say.
!macro LOOK PLACE
  StrCpy $1 "${PLACE}"
  System::Call 'kernel32::GetFileAttributesW(w r1) i .r0 ?e'
  Pop $1
  ${If} $0 = -1
    ; ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND
    ${If} $1 = 2
    ${OrIf} $1 = 3
      StrCpy $0 "own"
    ${Else}
      StrCpy $0 "unknown"
    ${EndIf}
  ${Else}
    IntOp $0 $0 & 0x400 ; FILE_ATTRIBUTE_REPARSE_POINT
    ${If} $0 = 0
      StrCpy $0 "own"
    ${Else}
      StrCpy $0 "link"
    ${EndIf}
  ${EndIf}
!macroend

!macro IF_OWN PLACE
  !insertmacro LOOK "${PLACE}"
  ${If} $0 == "own"
!macroend

!macro REFUSE_LINK PLACE
  !insertmacro LOOK "${PLACE}"
  ${If} $0 == "link"
    MessageBox MB_OK|MB_ICONSTOP "$(Link)$\r$\n${PLACE}" /SD IDOK
    SetErrorLevel 2
    Abort
  ${ElseIf} $0 != "own"
    MessageBox MB_OK|MB_ICONSTOP "$(Unread)$\r$\n${PLACE}" /SD IDOK
    SetErrorLevel 2
    Abort
  ${EndIf}
!macroend

; Windows lets nobody write to a program that runs. A silent run cannot ask, and stops.
!macro WAIT_UNTIL_CLOSED
  StrCpy $2 150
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
    ; Only a confirmed update waits for the last moments of the old process.
    ${If} $Updating == 1
    ${AndIf} $2 > 0
      IntOp $2 $2 - 1
      Sleep 100
      ${Continue}
    ${EndIf}
    ${If} ${Cmd} `MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(Running)" /SD IDCANCEL IDCANCEL`
      SetErrorLevel 2
      Abort
    ${EndIf}
  ${Loop}
!macroend

Function .onInit
  StrCpy $INSTDIR "${FOLDER}"
  ${If} ${Silent}
    ${GetParameters} $0
    ClearErrors
    ${GetOptions} $0 "/UPDATE" $1
    ${IfNot} ${Errors}
      StrCpy $Updating 1
    ${EndIf}
    ClearErrors
  ${EndIf}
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
  !insertmacro REFUSE_LINK "$INSTDIR"
  !insertmacro REFUSE_LINK "$INSTDIR\models"
  !insertmacro REFUSE_LINK "$INSTDIR\layout"
  !insertmacro REFUSE_LINK "$INSTDIR\translate"
  !insertmacro WAIT_UNTIL_CLOSED
  SetOutPath "$INSTDIR"
  ; Keep the old executable intact until the new files are on disk. Same volume for MoveFileEx.
  GetTempFileName $NewProgram "$INSTDIR"
  IfErrors failed
  File "/oname=$NewProgram" "${PROGRAM}"
  File "tyts.ico"
  File "..\..\LICENSE"
  File "..\..\NOTICE"
  File "..\..\THIRD-PARTY.txt"
  File "..\..\crates\tyts-app\assets\fonts\Inter-OFL.txt"
  File "..\..\crates\tyts-app\assets\fonts\JetBrainsMono-OFL.txt"
  SetOutPath "$INSTDIR\models"
  File "..\..\models\en-ru-uk.tzf"
  File "..\..\models\silero_vad.onnx"
  File "..\..\models\tinylid.bin"
  SetOutPath "$INSTDIR\layout"
  File "..\..\assets\layout\ar.txt"
  File "..\..\assets\layout\bg.txt"
  File "..\..\assets\layout\el.txt"
  File "..\..\assets\layout\en.txt"
  File "..\..\assets\layout\fa.txt"
  File "..\..\assets\layout\he.txt"
  File "..\..\assets\layout\ka.txt"
  File "..\..\assets\layout\mk.txt"
  File "..\..\assets\layout\ru.txt"
  File "..\..\assets\layout\uk.txt"
  SetOutPath "$INSTDIR\translate"
  File "..\..\assets\translate\bergamot.wasm"
  ; The shortcut starts Tyts in this folder.
  SetOutPath "$INSTDIR"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  IfErrors failed
  System::Call 'kernel32::MoveFileExW(w "$NewProgram", w "$INSTDIR\tyts.exe", i 9) i .r0'
  ${If} $0 == 0
    Goto failed
  ${EndIf}
  StrCpy $NewProgram ""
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
  ${If} $Updating == 1
    Exec '"$INSTDIR\tyts.exe"'
  ${EndIf}
  Goto done
failed:
  SetErrorLevel 2
  Abort
done:
SectionEnd

Function .onInstFailed
  ${If} $NewProgram != ""
    Delete "$NewProgram"
    ${If} $Updating == 1
      Exec '"$INSTDIR\tyts.exe"'
    ${EndIf}
  ${EndIf}
FunctionEnd

Section "Uninstall"
  !insertmacro IF_OWN "$INSTDIR"
    !insertmacro WAIT_UNTIL_CLOSED
    Delete "$INSTDIR\tyts.exe"
    Delete "$INSTDIR\tyts.ico"
    Delete "$INSTDIR\LICENSE"
    Delete "$INSTDIR\NOTICE"
    Delete "$INSTDIR\THIRD-PARTY.txt"
    Delete "$INSTDIR\Inter-OFL.txt"
    Delete "$INSTDIR\JetBrainsMono-OFL.txt"
    !insertmacro IF_OWN "$INSTDIR\models"
      Delete "$INSTDIR\models\en-ru-uk.tzf"
      Delete "$INSTDIR\models\silero_vad.onnx"
      Delete "$INSTDIR\models\tinylid.bin"
      RMDir "$INSTDIR\models"
    ${EndIf}
    !insertmacro IF_OWN "$INSTDIR\layout"
      Delete "$INSTDIR\layout\ar.txt"
      Delete "$INSTDIR\layout\bg.txt"
      Delete "$INSTDIR\layout\el.txt"
      Delete "$INSTDIR\layout\en.txt"
      Delete "$INSTDIR\layout\fa.txt"
      Delete "$INSTDIR\layout\he.txt"
      Delete "$INSTDIR\layout\ka.txt"
      Delete "$INSTDIR\layout\mk.txt"
      Delete "$INSTDIR\layout\ru.txt"
      Delete "$INSTDIR\layout\uk.txt"
      RMDir "$INSTDIR\layout"
    ${EndIf}
    !insertmacro IF_OWN "$INSTDIR\translate"
      Delete "$INSTDIR\translate\bergamot.wasm"
      RMDir "$INSTDIR\translate"
    ${EndIf}
    Delete "$INSTDIR\uninstall.exe"
    ; Only when empty: what Tyts did not put there stays.
    RMDir "$INSTDIR"
  ${EndIf}
  Delete "$SMPROGRAMS\${NAME}.lnk"
  DeleteRegKey HKCU "${UNINSTALL}"
  DeleteRegValue HKCU "${AT_LOGIN}" "${NAME}"
  DeleteRegValue HKCU "${AT_LOGIN_OFF}" "${NAME}"
SectionEnd
