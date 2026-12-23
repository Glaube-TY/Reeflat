Unicode true
ManifestDPIAware true
RequestExecutionLevel user
SetCompressor /SOLID lzma
Name "${APP}"
OutFile "${OUTPUT}"
InstallDir "$LOCALAPPDATA\Programs\${APP}"
!if "${EDITION}" == "release"
InstallDirRegKey HKCU "Software\Reeflat\Installer" "Directory"
!endif
!include "FileFunc.nsh"
Page directory
Page instfiles

Var Stage
Var Payload
Var Attempts
Var Lock
Var Previous

Function .onInit
  SetShellVarContext current
FunctionEnd

Section
  ClearErrors
  GetFullPathName $INSTDIR "$INSTDIR"
  StrCmp $INSTDIR "$LOCALAPPDATA\Reeflat" failed
  StrCmp $INSTDIR "$LOCALAPPDATA\ReeflatDev" failed
  StrCpy $0 "$INSTDIR"
check_ancestors:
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
  CreateDirectory "$INSTDIR"
  IfErrors failed
  System::Call 'kernel32::GetFileAttributesW(w "$INSTDIR") i .r0'
  IntCmp $0 -1 failed
  IntOp $0 $0 & 0x400
  IntCmp $0 0 0 failed failed
  System::Call 'kernel32::CreateFileW(w "$INSTDIR\.reeflat-install-lock", i 0x40010000, i 0, p 0, i 1, i 0x04000100, p 0) p .s'
  Pop $Lock
  StrCmp $Lock "-1" failed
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
  FileWrite $1 "${ASSETS}"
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
  StrCmp $Previous "" +2
  DetailPrint "Previous executable: $Previous"
!if "${EDITION}" == "release"
  WriteRegStr HKCU "Software\Reeflat\Installer" "Directory" "$INSTDIR"
  WriteRegStr HKCU "Software\Reeflat\Installer" "Version" "${VERSION}"
  CreateShortcut "$SMPROGRAMS\Reeflat.lnk" "$INSTDIR\Reeflat.exe"
!endif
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
