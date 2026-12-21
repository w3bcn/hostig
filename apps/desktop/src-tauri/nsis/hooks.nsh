; Antes de instalar encima o de desinstalar: parar los servidores y el supervisor
; con la CLI instalada, para no dejar ejecutables en uso ni MariaDB sin cerrar.
; `hostig stop` apaga la pila de forma normal (con su volcado); si el supervisor no
; está en marcha, los dos comandos fallan sin efecto.

!macro HOSTIG_PARAR
  ${If} ${FileExists} "$INSTDIR\hostig.exe"
    DetailPrint "Parando los servidores de Hostig..."
    nsExec::Exec '"$INSTDIR\hostig.exe" stop'
    Pop $0
    nsExec::Exec '"$INSTDIR\hostig.exe" supervisor stop'
    Pop $0
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro HOSTIG_PARAR
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro HOSTIG_PARAR
!macroend
