Unicode true
ManifestDPIAware true
ManifestSupportedOS all
RequestExecutionLevel user
SetCompressor /SOLID lzma
Name "${APP}"
BrandingText "Reeflat ${VERSION}"
!searchparse /noerrors "=${VERSION}" "=" PRODUCT_VERSION "-"
VIProductVersion "${PRODUCT_VERSION}.0"
VIAddVersionKey "ProductName" "${APP}"
VIAddVersionKey "CompanyName" "Reeflat"
VIAddVersionKey "FileDescription" "${APP} Setup"
VIAddVersionKey "LegalCopyright" "© Reeflat"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileVersion" "${VERSION}"
OutFile "${OUTPUT}"
InstallDir "$LOCALAPPDATA\Programs\${APP}"
ShowInstDetails hide
ShowUninstDetails hide
!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "FileFunc.nsh"
!include "Win\COM.nsh"
!include "Win\Propkey.nsh"
!define MUI_ICON "reeflat.ico"
!define MUI_UNICON "reeflat.ico"
!define MUI_HEADERIMAGE
!define MUI_HEADERIMAGE_RIGHT
!define MUI_HEADERIMAGE_BITMAP "installer-header.bmp"
!define MUI_WELCOMEFINISHPAGE_BITMAP "installer-sidebar.bmp"
!define MUI_UNWELCOMEFINISHPAGE_BITMAP "installer-sidebar.bmp"
!define MUI_WELCOMEPAGE_TITLE "$(WelcomeTitle)"
!define MUI_WELCOMEPAGE_TEXT "$(WelcomeBody)"
!insertmacro MUI_PAGE_WELCOME
!define MUI_PAGE_HEADER_TEXT "$(LocationTitle)"
!define MUI_PAGE_HEADER_SUBTEXT "$(LocationSubtitle)"
!define MUI_DIRECTORYPAGE_TEXT_TOP "$(LocationBody)"
!define MUI_PAGE_CUSTOMFUNCTION_SHOW ShowDesktopOption
!define MUI_PAGE_CUSTOMFUNCTION_LEAVE ReadDesktopOption
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_TITLE "$(DoneTitle)"
!define MUI_FINISHPAGE_TEXT "$(DoneBody)"
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_FUNCTION LaunchApplication
!define MUI_FINISHPAGE_RUN_TEXT "$(LaunchText)"
!define MUI_FINISHPAGE_NOREBOOTSUPPORT
!insertmacro MUI_PAGE_FINISH
!define MUI_PAGE_HEADER_TEXT "$(RemoveTitle)"
!define MUI_PAGE_HEADER_SUBTEXT "$(RemoveSubtitle)"
!define MUI_UNCONFIRMPAGE_TEXT_TOP "$(KeepDocuments)"
!define MUI_PAGE_CUSTOMFUNCTION_SHOW un.HighlightRetention
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!define MUI_FINISHPAGE_TITLE "$(RemovedTitle)"
!define MUI_FINISHPAGE_TEXT "$(RemovedBody)"
!define MUI_FINISHPAGE_NOREBOOTSUPPORT
!insertmacro MUI_UNPAGE_FINISH
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "SimpChinese"
SetFont /LANG=${LANG_ENGLISH} "Segoe UI" 9
SetFont /LANG=${LANG_SIMPCHINESE} "Microsoft YaHei UI" 9

!macro Text Key English Chinese
  LangString ${Key} ${LANG_ENGLISH} "${English}"
  LangString ${Key} ${LANG_SIMPCHINESE} "${Chinese}"
!macroend
!insertmacro Text WelcomeTitle "Welcome to ${APP}" "欢迎安装 ${APP}"
!insertmacro Text WelcomeBody "Organize notes, tasks and files in your own local workspace.$\r$\n$\r$\nSelect Next to choose where to install ${APP}." "在本地数据空间中整理笔记、任务和文件。$\r$\n$\r$\n点击“下一步”选择安装位置。"
!insertmacro Text LocationTitle "Install ${APP}" "选择安装位置"
!insertmacro Text LocationSubtitle "Choose a folder for the application." "选择存放 ${APP} 程序文件的文件夹。"
!insertmacro Text LocationBody "Your data spaces are stored separately." "数据空间与程序分开存放。"
!insertmacro Text DesktopText "Create a desktop shortcut" "创建桌面快捷方式"
!insertmacro Text DoneTitle "${APP} is installed" "${APP} 安装完成"
!insertmacro Text DoneBody "Create a data space or open an existing one." "现在可以新建或打开已有的数据空间。"
!insertmacro Text LaunchText "Launch ${APP} now" "立即启动 ${APP}"
!insertmacro Text RemoveTitle "Uninstall ${APP}?" "卸载 ${APP}？"
!insertmacro Text RemoveSubtitle "Review the installation folder below." "请确认下方的程序安装位置。"
!insertmacro Text KeepDocuments "Only the application will be removed.$\r$\n$\r$\nYour local data spaces and documents will be kept." "卸载仅移除程序文件。$\r$\n$\r$\n默认保留你的本地数据空间与文档。"
!insertmacro Text RemovedTitle "${APP} was removed" "已卸载 ${APP}"
!insertmacro Text RemovedBody "Your local data spaces and documents are still in their original folders." "你的本地数据空间与文档仍保存在原来的位置。"
!insertmacro Text InstallError "Installation stopped. Check the folder and shortcuts, close ${APP} and try again." "安装未完成。请检查安装目录和快捷方式，退出 ${APP} 后重试。"
!insertmacro Text RemoveError "Could not remove ${APP}. Close it and check the installation folder." "卸载未完成。请退出 ${APP} 并检查安装目录。"

Var Product
Var RegPath
Var Link
Var DesktopLink
Var DesktopOption
Var DesktopCheck
Var AppID
Var UninstallKey
Var Shortcut
Var LinkState
Var StagedLink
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
      Abort "$(RemoveError)"
    ${EndIf}
  ${EndIf}
!macroend

!macro ProductPaths
  StrCpy $RegPath "Software\$Product\Installer"
  StrCpy $UninstallKey "Software\Microsoft\Windows\CurrentVersion\Uninstall\$Product"
  StrCpy $Link "$SMPROGRAMS\$Product.lnk"
  StrCpy $DesktopLink "$DESKTOP\$Product.lnk"
!macroend

Function .onInit
  SetShellVarContext current
  StrCpy $Product "${APP}"
!if "${EDITION}" == "development"
  StrCpy $AppID "app.reeflat.desktop.dev"
!else
  StrCpy $AppID "app.reeflat.desktop"
!endif
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/ISOLATED" $1
  ${IfNot} ${Errors}
    StrCpy $Product "${APP}Isolated"
    StrCpy $AppID "${APP}.Isolated"
    StrCmp $INSTDIR "$LOCALAPPDATA\Programs\${APP}" 0 +2
    StrCpy $INSTDIR "$LOCALAPPDATA\Programs\$Product"
  ${EndIf}
  !insertmacro ProductPaths
  ReadRegStr $DesktopOption HKCU "$RegPath" "DesktopShortcut"
  StrCmp $DesktopOption "0" +2
  StrCpy $DesktopOption "1"
  IfSilent keep_target
  ReadRegStr $0 HKCU "$RegPath" "Directory"
  ${If} $0 != ""
    StrCpy $INSTDIR "$0"
  ${EndIf}
keep_target:
  ClearErrors
FunctionEnd

Function ShowDesktopOption
  System::Call '*(i 0,i 24,i 290,i 16)p.r0'
  System::Call 'user32::MapDialogRect(p $mui.DirectoryPage,p r0)'
  System::Call '*$0(i,i.r1,i.r2,i.r3)'
  System::Free $0
  System::Call 'user32::MoveWindow(p $mui.DirectoryPage.Text,i 0,i 0,i r2,i r1,i 1)'
  System::Call 'user32::CreateWindowExW(i 0,w "BUTTON",w "$(DesktopText)",i 0x50010003,i 0,i r1,i r2,i r3,p $mui.DirectoryPage,p 2100,p 0,p 0)p.r0'
  StrCpy $DesktopCheck $0
  SendMessage $mui.DirectoryPage.Text ${WM_GETFONT} 0 0 $1
  SendMessage $DesktopCheck ${WM_SETFONT} $1 1
  SendMessage $DesktopCheck ${BM_SETCHECK} $DesktopOption 0
FunctionEnd

Function ReadDesktopOption
  SendMessage $DesktopCheck ${BM_GETCHECK} 0 0 $DesktopOption
FunctionEnd

Function un.HighlightRetention
  SetCtlColors $mui.UnConfirmPage.Text 245396 transparent
FunctionEnd

Function LaunchApplication
  StrCmp $Product "${APP}" 0 done
  SetOutPath "$INSTDIR"
  Exec '"$INSTDIR\${APP}.exe"'
done:
FunctionEnd

!macro ShortcutOwnership Prefix
Function ${Prefix}InspectShortcut
  StrCpy $LinkState "foreign"
  System::Call 'kernel32::GetFileAttributesW(w "$Shortcut") i .r0'
  ${If} $0 == -1
    StrCpy $LinkState "missing"
    Return
  ${EndIf}
  IntOp $0 $0 & 0x410
  StrCmp $0 0 0 done
  !insertmacro ComHlpr_CreateInProcInstance ${CLSID_ShellLink} ${IID_IShellLink} r0 ".r9"
  StrCmp $9 0 0 done
  ${IUnknown::QueryInterface} $0 '("${IID_IPersistFile}",.r1).r9'
  StrCmp $9 0 0 release
  ${IPersistFile::Load} $1 '("$Shortcut",${STGM_READ}).r9'
  ${IUnknown::Release} $1 ""
  StrCmp $9 0 0 release
  ${IShellLink::GetPath} $0 '(.r2,${NSIS_MAX_STRLEN},0,4).r9'
  StrCmp $9 0 0 release
  StrCmp $2 "$INSTDIR\${APP}.exe" 0 release
  ${IShellLink::GetArguments} $0 '(.r2,${NSIS_MAX_STRLEN}).r9'
  StrCmp $9 0 0 release
  StrCmp $2 "" 0 release
  StrCpy $LinkState "owned"
release:
  ${IUnknown::Release} $0 ""
done:
FunctionEnd
!macroend
!insertmacro ShortcutOwnership ""
!insertmacro ShortcutOwnership "un."

Function SaveShortcut
  Call InspectShortcut
  StrCmp $LinkState "foreign" failed
  ${GetParent} "$Shortcut" $0
  ClearErrors
  GetTempFileName $StagedLink "$0"
  IfErrors failed
  !insertmacro ComHlpr_CreateInProcInstance ${CLSID_ShellLink} ${IID_IShellLink} r0 ".r9"
  StrCmp $9 0 0 discard
  ${IShellLink::SetPath} $0 '("$INSTDIR\${APP}.exe").r9'
  StrCmp $9 0 0 release
  ${IShellLink::SetWorkingDirectory} $0 '("$INSTDIR").r9'
  StrCmp $9 0 0 release
  ${IShellLink::SetIconLocation} $0 '("$INSTDIR\${APP}.exe",0).r9'
  StrCmp $9 0 0 release
  ${IUnknown::QueryInterface} $0 '("${IID_IPropertyStore}",.r1).r9'
  StrCmp $9 0 0 release
  System::Call '*${SYSSTRUCT_PROPERTYKEY}(${PKEY_AppUserModel_ID})p.r2'
  System::Call '*(&w128 "$AppID")p.r3'
  System::Call '*${SYSSTRUCT_PROPVARIANT}(${VT_LPWSTR},,&i4 r3)p.r4'
  ${IPropertyStore::SetValue} $1 '($2,$4).r9'
  System::Free $3
!if "${EDITION}" == "release"
  ${If} $9 == 0
  ${AndIf} $Product == "${APP}"
    System::Call '*$2${SYSSTRUCT_PROPERTYKEY}(${PKEY_AppUserModel_ToastActivatorCLSID})'
    System::Call '*(&g16 "{40AACFE4-6D7B-46A8-9693-77D723FC5E66}")p.r3'
    System::Call '*$4${SYSSTRUCT_PROPVARIANT}(${VT_CLSID},,&i4 r3)'
    ${IPropertyStore::SetValue} $1 '($2,$4).r9'
    System::Free $3
  ${EndIf}
!endif
  System::Free $2
  System::Free $4
  ${If} $9 == 0
    ${IPropertyStore::Commit} $1 '().r9'
  ${EndIf}
  ${IUnknown::Release} $1 ""
  StrCmp $9 0 0 release
  ${IUnknown::QueryInterface} $0 '("${IID_IPersistFile}",.r1).r9'
  StrCmp $9 0 0 release
  ${IPersistFile::Save} $1 '("$StagedLink",1).r9'
  ${IUnknown::Release} $1 ""
release:
  ${IUnknown::Release} $0 ""
  StrCmp $9 0 0 discard
  ${If} $LinkState == "owned"
    System::Call 'kernel32::MoveFileExW(w "$StagedLink", w "$Shortcut", i 9) i .r0'
    StrCpy $1 0x2000
  ${Else}
    System::Call 'kernel32::MoveFileExW(w "$StagedLink", w "$Shortcut", i 8) i .r0'
    StrCpy $1 2
  ${EndIf}
  StrCmp $0 1 0 discard
  System::Call 'shell32::SHChangeNotify(i r1,i 0x1005,w "$Shortcut",p 0)'
  ClearErrors
  Return
discard:
  Delete "$StagedLink"
failed:
  SetErrors
FunctionEnd

!macro RemoveOwnedShortcut Prefix Path
  StrCpy $Shortcut "${Path}"
  Call ${Prefix}InspectShortcut
  ${If} $LinkState == "owned"
    ClearErrors
    Delete "$Shortcut"
!if "${Prefix}" == "un."
    IfErrors 0 +2
    Abort "$(RemoveError)"
!else
    IfErrors failed_locked
!endif
    System::Call 'shell32::SHChangeNotify(i 4,i 0x1005,w "$Shortcut",p 0)'
  ${EndIf}
!macroend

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
  System::Call 'kernel32::GetFileAttributesW(w "$INSTDIR\Uninstall.exe") i .r0'
  IntOp $0 $0 & 0x411
  IntCmp $0 0 0 failed_locked failed_locked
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
  StrCpy $Shortcut "$Link"
  Call InspectShortcut
  StrCmp $LinkState "foreign" failed_locked
  ${If} $DesktopOption == "1"
    StrCpy $Shortcut "$DesktopLink"
    Call InspectShortcut
    StrCmp $LinkState "foreign" failed_locked
  ${EndIf}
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
  SetOutPath "$INSTDIR"
  IfErrors failed_locked
  StrCpy $Shortcut "$Link"
  Call SaveShortcut
  IfErrors failed_locked
  ${If} $DesktopOption == "1"
    StrCpy $Shortcut "$DesktopLink"
    Call SaveShortcut
    IfErrors failed_locked
  ${Else}
    ReadRegStr $0 HKCU "$RegPath" "DesktopShortcut"
    ${If} $0 == "1"
      !insertmacro RemoveOwnedShortcut "" "$DesktopLink"
    ${EndIf}
  ${EndIf}
  ClearErrors
  FileOpen $0 "$INSTDIR\Uninstall.exe" r
  IfErrors failed_locked
  FileSeek $0 0 END $1
  FileClose $0
  IntOp $1 $1 / 1024
  IntOp $1 $1 + ${APP_KIB}
  WriteRegStr HKCU "$RegPath" "Directory" "$INSTDIR"
  WriteRegStr HKCU "$RegPath" "Version" "${VERSION}"
  WriteRegStr HKCU "$RegPath" "DesktopShortcut" "$DesktopOption"
  WriteRegStr HKCU "$UninstallKey" "DisplayName" "$Product"
  WriteRegStr HKCU "$UninstallKey" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "$UninstallKey" "DisplayIcon" '"$INSTDIR\${APP}.exe",0'
  WriteRegStr HKCU "$UninstallKey" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "$UninstallKey" "Publisher" "Reeflat"
  WriteRegDWORD HKCU "$UninstallKey" "NoModify" 1
  WriteRegDWORD HKCU "$UninstallKey" "NoRepair" 1
  WriteRegDWORD HKCU "$UninstallKey" "EstimatedSize" $1
  ${If} $Product == "${APP}"
    WriteRegStr HKCU "$UninstallKey" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  ${Else}
    WriteRegStr HKCU "$UninstallKey" "UninstallString" '"$INSTDIR\Uninstall.exe" /ISOLATED'
  ${EndIf}
  IfErrors failed_locked
  ReadRegStr $0 HKCU "$RegPath" "Directory"
  StrCmp $0 "$INSTDIR" 0 failed_locked
  IfFileExists "$Link" 0 failed_locked
  StrCmp $Previous "" +2
  Delete "$Previous"
  System::Call 'kernel32::CloseHandle(p $Lock)'
  Goto done
failed_locked:
  ${If} $Previous != ""
    ${If} $Payload == ""
      System::Call 'kernel32::MoveFileExW(w "$Previous", w "$INSTDIR\${APP}.exe", i 9) i .r0'
    ${Else}
      Delete "$Previous"
    ${EndIf}
  ${EndIf}
  StrCmp $Payload "" +2
  Delete "$Payload"
  System::Call 'kernel32::CloseHandle(p $Lock)'
failed:
  SetErrorLevel 2
  Abort "$(InstallError)"
done:
SectionEnd

Section "Uninstall"
  SetErrorLevel 2
  SetShellVarContext current
  StrCpy $Product "${APP}Isolated"
  !insertmacro ProductPaths
  ReadRegStr $0 HKCU "$RegPath" "Directory"
  StrCmp $0 "$INSTDIR" authorized
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/ISOLATED" $1
  IfErrors +2
  Abort "$(RemoveError)"
  StrCpy $Product "${APP}"
  !insertmacro ProductPaths
  ReadRegStr $0 HKCU "$RegPath" "Directory"
  StrCmp $0 "$INSTDIR" authorized
  Abort "$(RemoveError)"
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
  Abort "$(RemoveError)"
  ClearErrors
  Delete "$INSTDIR\${APP}.exe"
  IfErrors 0 +2
  Abort "$(RemoveError)"
  ReadRegStr $0 HKCU "$RegPath" "DesktopShortcut"
  ${If} $0 == "1"
    !insertmacro RemoveOwnedShortcut "un." "$DesktopLink"
  ${EndIf}
  !insertmacro RemoveOwnedShortcut "un." "$Link"
  !include "${REMOVAL}"
  Delete "$INSTDIR\${ASSETS}\.reeflat-complete"
  RMDir "$INSTDIR\${ASSETS}"
  RMDir "$INSTDIR\licenses"
  DeleteRegKey HKCU "$UninstallKey"
  DeleteRegKey HKCU "$RegPath"
  DeleteRegKey /ifempty HKCU "Software\$Product"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  SetErrorLevel 0
SectionEnd
