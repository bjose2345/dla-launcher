; Included by the Tauri NSIS template (bundle > windows > nsis > installerHooks).
;
; Up to 0.1.0-alpha.7 the program was dla-launcher-tauri.exe, with dla-7zip.exe,
; 7z.dll and dla-cloudflared.exe beside it; they now live in tools\ (ADR 0096),
; and their license texts in licenses\ are shown in About instead (ADR 0097).
; The template closes only a running program of the new name and moves only
; the Start menu shortcut, and the desktop shortcut when its finish page box
; stays ticked, so an update over an old install closes the old program first
; and takes the old files away afterwards.

!define DLA_OLD_PROGRAM "dla-launcher-tauri.exe"
!define DLA_PINNED_TASKBAR "$APPDATA\Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar"

!macro NSIS_HOOK_PREINSTALL
  ${If} ${FileExists} "$INSTDIR\${DLA_OLD_PROGRAM}"
    nsis_tauri_utils::FindProcess "${DLA_OLD_PROGRAM}"
    Pop $R0
    ${If} $R0 = 0
      ${IfNot} ${Silent}
      ${AndIf} $PassiveMode <> 1
        nsis_tauri_utils::StrReplace "$(appRunningOkKill)" "{{product_name}}" "${PRODUCTNAME}"
        Pop $R2
        ${If} ${Cmd} `MessageBox MB_OKCANCEL "$R2" IDCANCEL`
          nsis_tauri_utils::StrReplace "$(appRunning)" "{{product_name}}" "${PRODUCTNAME}"
          Pop $R1
          Abort $R1
        ${EndIf}
      ${EndIf}
      nsis_tauri_utils::KillProcess "${DLA_OLD_PROGRAM}"
      Pop $R0
      ${If} $R0 = 1
        nsis_tauri_utils::StrReplace "$(failedToKillApp)" "{{product_name}}" "${PRODUCTNAME}"
        Pop $R3
        Abort $R3
      ${EndIf}
      ; The process is gone; its file can stay locked for a moment longer.
      Sleep 1000
    ${EndIf}
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ; /REBOOTOK: a file still in use goes at the next restart instead of staying.
  Delete /REBOOTOK "$INSTDIR\${DLA_OLD_PROGRAM}"
  Delete /REBOOTOK "$INSTDIR\dla-7zip.exe"
  Delete /REBOOTOK "$INSTDIR\7z.dll"
  Delete /REBOOTOK "$INSTDIR\dla-cloudflared.exe"
  ; RMDir without /r: the folder goes only when nothing else is in it.
  Delete "$INSTDIR\licenses\7-Zip.txt"
  Delete "$INSTDIR\licenses\cloudflared.txt"
  Delete "$INSTDIR\licenses\JMnedict.txt"
  RMDir "$INSTDIR\licenses"

  !insertmacro IsShortcutTarget "$DESKTOP\${PRODUCTNAME}.lnk" "$INSTDIR\${DLA_OLD_PROGRAM}"
  Pop $0
  ${If} $0 = 1
    !insertmacro SetShortcutTarget "$DESKTOP\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
  ${EndIf}

  ; Taskbar pins are copies of a shortcut in the profile of the user who runs
  ; the installer; a pin of the old program would point at a deleted file.
  SetShellVarContext current
  FindFirst $R8 $R9 "${DLA_PINNED_TASKBAR}\*.lnk"
  ${DoWhile} $R9 != ""
    !insertmacro IsShortcutTarget "${DLA_PINNED_TASKBAR}\$R9" "$INSTDIR\${DLA_OLD_PROGRAM}"
    Pop $0
    ${If} $0 = 1
      !insertmacro SetShortcutTarget "${DLA_PINNED_TASKBAR}\$R9" "$INSTDIR\${MAINBINARYNAME}.exe"
    ${EndIf}
    FindNext $R8 $R9
  ${Loop}
  FindClose $R8
  !insertmacro SetContext
!macroend
