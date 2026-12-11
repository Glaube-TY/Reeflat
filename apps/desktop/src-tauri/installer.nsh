!macro NSIS_HOOK_POSTINSTALL
  WriteRegStr HKCU "Software\Reeflat\Installer" "Directory" "$INSTDIR"
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ReadRegStr $0 HKCU "Software\Reeflat\Installer" "Directory"
  ${If} $0 == "$INSTDIR"
    DeleteRegValue HKCU "Software\Reeflat\Installer" "Directory"
  ${EndIf}
!macroend
