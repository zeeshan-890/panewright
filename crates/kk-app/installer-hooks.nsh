; Extra steps of the Windows installer. Everything goes to the settings of the user who installs
; (HKCU), so no administrator rights are needed, and the uninstaller removes all of it.
;
; 1. `karkhana` in the PATH, so that `karkhana .` or `karkhana C:\some\folder` works in a terminal.
; 2. "Open with Karkhana" in the right-click menu of a folder and of the empty space inside one.

; The PATH is changed by a PowerShell script and not with NSIS strings, which are cut at 1024
; characters and would damage a long PATH. The script is kept in the install folder until the
; uninstaller has used it.
!macro KK_EDIT_PATH action
  System::Call 'kernel32::SetEnvironmentVariable(t "KK_DIR", t "$INSTDIR")'
  System::Call 'kernel32::SetEnvironmentVariable(t "KK_ACT", t "${action}")'
  nsExec::Exec '"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$INSTDIR\installer-path.ps1"'
  Pop $0
  ; Tells running programs, such as Explorer, that the PATH has changed.
  System::Call 'user32::SendMessageTimeoutW(i 0xffff, i 0x1A, i 0, t "Environment", i 2, i 5000, *i .r0)'
!macroend

!macro NSIS_HOOK_POSTINSTALL
  WriteRegStr HKCU "Software\Classes\Directory\shell\Karkhana" "" "Open with Karkhana"
  WriteRegStr HKCU "Software\Classes\Directory\shell\Karkhana" "Icon" "$\"$INSTDIR\karkhana.exe$\""
  WriteRegStr HKCU "Software\Classes\Directory\shell\Karkhana\command" "" "$\"$INSTDIR\karkhana.exe$\" $\"%1$\""
  WriteRegStr HKCU "Software\Classes\Directory\Background\shell\Karkhana" "" "Open with Karkhana"
  WriteRegStr HKCU "Software\Classes\Directory\Background\shell\Karkhana" "Icon" "$\"$INSTDIR\karkhana.exe$\""
  WriteRegStr HKCU "Software\Classes\Directory\Background\shell\Karkhana\command" "" "$\"$INSTDIR\karkhana.exe$\" $\"%V$\""
  SetOutPath "$INSTDIR"
  File "${TAURIDIR}\installer-path.ps1"
  !insertmacro KK_EDIT_PATH "add"
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro KK_EDIT_PATH "remove"
  Delete "$INSTDIR\installer-path.ps1"
  DeleteRegKey HKCU "Software\Classes\Directory\shell\Karkhana"
  DeleteRegKey HKCU "Software\Classes\Directory\Background\shell\Karkhana"
!macroend
