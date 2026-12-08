!macro NSIS_HOOK_POSTINSTALL
  DetailPrint "Checking the tracing device and engine..."
  nsExec::ExecToStack /TIMEOUT=30000 '"$INSTDIR\xync-svg-cli.exe" doctor'
  Pop $0
  Pop $1
  DetailPrint "$1"
  ${If} $0 != 0
    DetailPrint "Open the Engine page for hardware and setup details."
  ${EndIf}
!macroend
