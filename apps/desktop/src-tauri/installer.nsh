!macro NSIS_HOOK_POSTINSTALL
  WriteRegStr HKCU "Software\Reeflat\Installer" "Directory" "$INSTDIR"
  WriteRegStr HKCU "Software\Reeflat\Installer" "Version" "${VERSION}"
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ReadRegStr $0 HKCU "Software\Reeflat\Installer" "Directory"
  ${If} $0 == "$INSTDIR"
    DeleteRegValue HKCU "Software\Reeflat\Installer" "Directory"
    DeleteRegValue HKCU "Software\Reeflat\Installer" "Version"
  ${EndIf}
!macroend
