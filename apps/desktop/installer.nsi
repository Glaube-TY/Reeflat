Unicode true
ManifestDPIAware true
RequestExecutionLevel user
SetCompressor /SOLID lzma
Name "${APP}"
OutFile "${OUTPUT}"
InstallDir "$LOCALAPPDATA\Programs\${APP}"
!include "LogicLib.nsh"
!include "FileFunc.nsh"
Page directory
Page instfiles

Var Product
Var RegPath
Var Link
Var Stage
Var Payload
Var Attempts
Var Lock
Var Previous

!macro CheckDirectory Path
  System::Call 'kernel32::GetFileAttributesW(w "${Path}") i .r0'
  ${If} $0 != -1
    IntOp $0 $0 & 0x410
    ${If} $0 != 16
      Abort
    ${EndIf}
  ${EndIf}
!macroend

!macro ProductPaths
  StrCpy $RegPath "Software\$Product\Installer"
  StrCpy $Link "$SMPROGRAMS\$Product.lnk"
!macroend

Function .onInit
  SetShellVarContext current
  StrCpy $Product "${APP}"
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/ISOLATED" $1
  ${IfNot} ${Errors}
    StrCpy $Product "${APP}Isolated"
  ${EndIf}
  !insertmacro ProductPaths
  IfSilent keep_target
  ReadRegStr $0 HKCU "$RegPath" "Directory"
  ${If} $0 != ""
    StrCpy $INSTDIR "$0"
  ${EndIf}
keep_target:
  ClearErrors
FunctionEnd

Section
  ClearErrors
  System::Call 'kernel32::GetFullPathNameW(w "$INSTDIR", i ${NSIS_MAX_STRLEN}, w .r0, p 0) i .r1'
  IntCmp $1 0 failed failed
  IntCmp $1 ${NSIS_MAX_STRLEN} failed 0 failed
  StrCpy $INSTDIR $0
  StrCmp $INSTDIR "$LOCALAPPDATA\Reeflat" failed
  StrCmp $INSTDIR "$LOCALAPPDATA\ReeflatDev" failed
  StrCpy $0 "$INSTDIR"
check_ancestors:
  StrCmp $0 "$LOCALAPPDATA\Reeflat" failed
  StrCmp $0 "$LOCALAPPDATA\ReeflatDev" failed
  StrCmp $0 "$LOCALAPPDATA\ReeflatPortable" failed
  System::Call 'kernel32::GetFileAttributesW(w r0) i .r1'
  IntCmp $1 -1 parent
  IntOp $1 $1 & 0x400
  IntCmp $1 0 parent failed failed
parent:
  ${GetParent} "$0" $1
  StrCmp $1 "" create
  StrCmp $1 $0 create
  StrCpy $0 $1
  Goto check_ancestors
create:
  ${GetRoot} "$INSTDIR" $0
  StrCmp "$0\" "$INSTDIR" failed
  StrCmp "$0" "$INSTDIR" failed
  StrCpy $0 "$LOCALAPPDATA"
check_profile:
  StrCmp $0 "$INSTDIR" failed
  ${GetParent} "$0" $1
  StrCmp $1 "" checked
  StrCmp $1 $0 checked
  StrCpy $0 $1
  Goto check_profile
checked:
  ClearErrors
  CreateDirectory "$INSTDIR"
  IfErrors failed
  System::Call 'kernel32::GetFileAttributesW(w "$INSTDIR") i .r0'
  IntCmp $0 -1 failed
  IntOp $0 $0 & 0x400
  IntCmp $0 0 0 failed failed
  System::Call 'kernel32::CreateFileW(w "$INSTDIR\.reeflat-install-lock", i 0x40010000, i 0, p 0, i 1, i 0x04000100, p 0) p .s'
  Pop $Lock
  StrCmp $Lock "-1" failed
  ReadRegStr $1 HKCU "$RegPath" "Directory"
  StrCmp $1 "" new_install
  StrCmp $1 "$INSTDIR" 0 failed_locked
  IfFileExists "$INSTDIR\reeflat.json" failed_locked
  IfFileExists "$INSTDIR\${APP}.exe" 0 failed_locked
  IfFileExists "$INSTDIR\Uninstall.exe" 0 failed_locked
  Goto owned
new_install:
  IfFileExists "$Link" failed_locked
  FindFirst $2 $3 "$INSTDIR\*.*"
next_entry:
  StrCmp $3 "" empty
  StrCmp $3 "." advance
  StrCmp $3 ".." advance
  StrCmp $3 ".reeflat-install-lock" advance
  FindClose $2
  Goto failed_locked
advance:
  FindNext $2 $3
  Goto next_entry
empty:
  FindClose $2
owned:
  ClearErrors
  IfFileExists "$INSTDIR\${ASSETS}\.reeflat-complete" assets_ready
  System::Call 'kernel32::GetFileAttributesW(w "$INSTDIR\${ASSETS}") i .r0'
  IntCmp $0 -1 0 failed_locked failed_locked
  GetTempFileName $Stage "$INSTDIR"
  IfErrors failed_locked
  Delete "$Stage"
  CreateDirectory "$Stage"
  IfErrors failed_locked
  SetOutPath "$Stage"
  IfErrors failed_locked
  SetOverwrite try
  File /r "${PAYLOAD}\${ASSETS}\*.*"
  IfErrors failed_locked
  FileOpen $1 "$Stage\.reeflat-complete" w
  IfErrors failed_locked
  FileWrite $1 "${DIGEST}"
  FileClose $1
  IfErrors failed_locked
  SetOutPath "$INSTDIR"
  Rename "$Stage" "$INSTDIR\${ASSETS}"
  IfErrors failed_locked
assets_ready:
  System::Call 'kernel32::GetFileAttributesW(w "$INSTDIR\${ASSETS}") i .r0'
  IntOp $0 $0 & 0x410
  IntCmp $0 0x10 0 failed_locked failed_locked
  GetTempFileName $Payload "$INSTDIR"
  IfErrors failed_locked
  SetOverwrite try
  File "/oname=$Payload" "${PAYLOAD}\${APP}.exe"
  IfErrors failed_locked
  nsExec::ExecToStack '"$Payload" --verify-assets "$INSTDIR\${ASSETS}" ${DIGEST}'
  Pop $0
  Pop $1
  StrCmp $0 "0" +2
  Goto failed_locked
  System::Call 'kernel32::GetFileAttributesW(w "$INSTDIR\licenses") i .r0'
  IntCmp $0 -1 licenses
  IntOp $0 $0 & 0x410
  IntCmp $0 0x10 licenses failed_locked failed_locked
licenses:
  SetOutPath "$INSTDIR\licenses"
  IfErrors failed_locked
  File /r "${PAYLOAD}\licenses\*.*"
  IfErrors failed_locked
  IfFileExists "$INSTDIR\${APP}.exe" 0 ready_to_replace
  System::Call 'kernel32::GetFileAttributesW(w "$INSTDIR\${APP}.exe") i .r0'
  IntOp $0 $0 & 0x410
  IntCmp $0 0 0 failed_locked failed_locked
  GetTempFileName $Previous "$INSTDIR"
  IfErrors failed_locked
  System::Call 'kernel32::CopyFileW(w "$INSTDIR\${APP}.exe", w "$Previous", i 0) i .r0'
  IntCmp $0 1 ready_to_replace
  Delete "$Previous"
  Goto failed_locked
ready_to_replace:
  StrCpy $Attempts 40
replace:
  System::Call 'kernel32::MoveFileExW(w "$Payload", w "$INSTDIR\${APP}.exe", i 9) i .r0'
  IntCmp $0 1 replaced
  IntOp $Attempts $Attempts - 1
  IntCmp $Attempts 0 failed_locked
  Sleep 250
  Goto replace
replaced:
  StrCpy $Payload ""
  ClearErrors
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  IfErrors failed_locked
  WriteRegStr HKCU "$RegPath" "Directory" "$INSTDIR"
  WriteRegStr HKCU "$RegPath" "Version" "${VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\$Product" "DisplayName" "$Product"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\$Product" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\$Product" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  CreateShortcut "$Link" "$INSTDIR\${APP}.exe"
  IfErrors failed_locked
  ReadRegStr $0 HKCU "$RegPath" "Directory"
  StrCmp $0 "$INSTDIR" 0 failed_locked
  IfFileExists "$Link" 0 failed_locked
  StrCmp $Previous "" +2
  Delete "$Previous"
  System::Call 'kernel32::CloseHandle(p $Lock)'
  Goto done
failed_locked:
  StrCmp $Payload "" +2
  Delete "$Payload"
  System::Call 'kernel32::CloseHandle(p $Lock)'
failed:
  SetErrorLevel 2
  Abort "Installation did not complete. Existing application and workspaces were retained."
done:
SectionEnd

Section "Uninstall"
  SetErrorLevel 2
  SetShellVarContext current
  StrCpy $Product "${APP}Isolated"
  !insertmacro ProductPaths
  ReadRegStr $0 HKCU "$RegPath" "Directory"
  StrCmp $0 "$INSTDIR" authorized
  StrCpy $Product "${APP}"
  !insertmacro ProductPaths
  ReadRegStr $0 HKCU "$RegPath" "Directory"
  StrCmp $0 "$INSTDIR" authorized
  Abort
authorized:
  StrCpy $1 "$INSTDIR"
check_parent:
  !insertmacro CheckDirectory "$1"
  ${GetParent} "$1" $2
  StrCmp $2 "" verified
  StrCmp $1 $2 verified
  StrCpy $1 $2
  Goto check_parent
verified:
  ReadRegStr $0 HKCU "$RegPath" "Version"
  StrCmp $0 "${VERSION}" +2
  Abort
  ClearErrors
  Delete "$INSTDIR\${APP}.exe"
  IfErrors 0 +2
  Abort
  !include "${REMOVAL}"
  Delete "$INSTDIR\${ASSETS}\.reeflat-complete"
  RMDir "$INSTDIR\${ASSETS}"
  RMDir "$INSTDIR\licenses"
  Delete "$Link"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\$Product"
  DeleteRegKey HKCU "$RegPath"
  DeleteRegKey /ifempty HKCU "Software\$Product"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  SetErrorLevel 0
SectionEnd
