; An older version of the part for direct recording (crates/game-hook), whose name changes every time.
!macro NSIS_HOOK_PREINSTALL
  Delete "$INSTDIR\cliper-game-hook-*.dll"
!macroend

; Removes what Cliper sets in Windows for itself. Recorded clips are never touched.
!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    Delete /REBOOTOK "$INSTDIR\cliper-game-hook-*.dll"
    ; The graphics chip Cliper runs on.
    DeleteRegValue HKCU "Software\Microsoft\DirectX\UserGpuPreferences" "$INSTDIR\cliper.exe"
    ${If} $DeleteAppDataCheckboxState = 1
      ; The YouTube sign-in in the Windows Credential Manager (type 1 is "generic").
      System::Call 'advapi32::CredDeleteW(w "Cliper/YouTube", i 1, i 0)'
    ${EndIf}
  ${EndIf}
!macroend
