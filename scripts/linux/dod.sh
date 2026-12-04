#!/usr/bin/env bash
# Prueba de la definición de hecho (docs/ARCHITECTURE.md) en Linux x64: fase 1b.
#
# Sin dependencias fuera de bash y coreutils: los puertos y el HTTP se prueban con
# /dev/tcp, para poder correr en contenedores mínimos (sistema «limpio»).
#
#   1. hostig start: descarga, verifica, arranca y responde con el health check.
#   2. hostig stop: vuelca, apaga MariaDB con su comando, puertos libres, procesos
#      fuera, línea de apagado en el log.
#   3. Con el puerto HTTP ocupado, start no lanza nada, nombra al ocupante y
#      propone otro puerto.
#   4. Cerrar la ventana deja los servidores en marcha; stop desde la CLI los
#      apaga. Solo si hay hostig-desktop en el kit y un DISPLAY.
#   5. Ni archivos de arranque de shell ni PATH tocados, ni escrituras en $HOME
#      fuera de la carpeta de datos.
#   6. En un sistema limpio (contenedor de la distribución), las librerías del
#      sistema que piden los runtimes están o el error dice cuál falta.
#
# Uso: dod.sh [carpeta_del_kit]   (por defecto, la del script)
# Deja el informe en <kit>/resultados/<fecha>/informe.md y sale con 1 si algo falla.
set -uo pipefail

kit="$(cd "${1:-$(dirname "$0")}" && pwd)"
hostig="$kit/hostig"
desktop="$kit/hostig-desktop"
stamp="$(date +%Y%m%d-%H%M%S)"
results="$kit/resultados/$stamp"
mkdir -p "$results"
exec > >(tee "$results/consola.txt") 2>&1

[ -x "$hostig" ] || { echo "falta $hostig en el kit"; exit 2; }
[ -x "$kit/hostig-supervisor" ] || { echo "falta hostig-supervisor en el kit"; exit 2; }

data="${XDG_DATA_HOME:-$HOME/.local/share}/hostig-dod/$stamp"
mkdir -p "$data"
export HOSTIG_DATA_DIR="$data"
echo "Carpeta de datos: $data"
# Solo para depurar este guion sin red: copia runtimes ya descargados. El punto 1
# deja de probar la descarga y el informe lo dice.
seeded=""
if [ -n "${HOSTIG_DOD_RUNTIMES_CACHE:-}" ]; then
  cp -a "$HOSTIG_DOD_RUNTIMES_CACHE" "$data/runtimes"
  seeded=" (runtimes copiados de HOSTIG_DOD_RUNTIMES_CACHE: descarga no probada)"
fi

http_port=8080
db_port=3306
report=()
failed=0
add() { # id nombre resultado detalle
  report+=("| $1 | $2 | $3 | ${4//|//} |")
  echo "[$3] $1 $2: $4"
  [ "$3" = "FALLO" ] && failed=1
  return 0
}

port_busy() { (exec 3<>"/dev/tcp/127.0.0.1/$1") 2>/dev/null; }
http_status() { # puerto ruta → código HTTP
  local line
  exec 4<>"/dev/tcp/127.0.0.1/$1" || return 1
  printf 'GET %s HTTP/1.0\r\nHost: 127.0.0.1\r\n\r\n' "$2" >&4
  IFS= read -r -t 10 line <&4 || true
  exec 4>&-
  echo "$line" | awk '{print $2}'
}
server_pids() { # httpd, php-cgi y mariadbd de esta carpeta de datos
  local p exe
  for p in /proc/[0-9]*; do
    exe=$(readlink "$p/exe" 2>/dev/null) || continue
    case "$exe" in
      "$data"/runtimes/*/httpd|"$data"/runtimes/*/php-cgi|"$data"/runtimes/*/mariadbd) echo "${p#/proc/} $exe" ;;
    esac
  done
}
wait_until() { # segundos comando...
  local deadline=$((SECONDS + $1)); shift
  until "$@"; do [ $SECONDS -ge $deadline ] && return 1; sleep 0.5; done
}
stack_state() { "$hostig" status 2>/dev/null | tr -d '\n ' ; }
stack_running() { stack_state | grep -q '"apache":{[^}]*"state":"running"' && stack_state | grep -q '"mariadb":{[^}]*"state":"running"'; }
no_servers() { [ -z "$(server_pids)" ]; }

# --- Estado previo (punto 5) -------------------------------------------------
marker="$results/.inicio"
touch "$marker"
rc_files=("$HOME/.bashrc" "$HOME/.profile" "$HOME/.bash_profile" "$HOME/.zshrc" "$HOME/.config/fish/config.fish" /etc/environment /etc/profile)
rc_before=$(for f in "${rc_files[@]}"; do [ -f "$f" ] && sha256sum "$f"; done)
path_before="$PATH"
. /etc/os-release 2>/dev/null || true
system="${PRETTY_NAME:-desconocido}"

# --- 1. start ----------------------------------------------------------------
t0=$SECONDS
out=$("$hostig" start --http-port "$http_port" --db-port "$db_port" 2>&1); code=$?
secs=$((SECONDS - t0))
if [ $code -ne 0 ]; then
  add 1 "hostig start" FALLO "código $code: $(echo "$out" | tail -3 | tr '\n' ' ')"
  start_ok=0
else
  health=$(http_status "$http_port" /__hostig/health)
  procs=$(server_pids)
  names=$(echo "$procs" | awk '{print $2}' | xargs -n1 basename 2>/dev/null | sort -u | tr '\n' ' ')
  if [ "$health" = "200" ] && stack_running && echo "$names" | grep -q httpd && echo "$names" | grep -q php-cgi && echo "$names" | grep -q mariadbd; then
    add 1 "hostig start" OK "en ${secs} s; health 200; procesos desde el runtime: $names$seeded"
    start_ok=1
  else
    add 1 "hostig start" FALLO "health=$health procesos=[$names] estado=$(stack_state)"
    start_ok=0
  fi
fi

# --- 2. stop -----------------------------------------------------------------
# Datos de usuario que volcar: una instalación nueva no tiene esquemas propios.
client=$(find "$data/runtimes/mariadb" -path '*/bin/mariadb' \( -type f -o -type l \) 2>/dev/null | head -1)
admin=$(find "$data/instances" -name admin.cnf 2>/dev/null | head -1)
if [ -n "$client" ] && [ -n "$admin" ]; then
  "$client" --defaults-extra-file="$admin" -e \
    "CREATE DATABASE IF NOT EXISTS hostig_dod; CREATE TABLE IF NOT EXISTS hostig_dod.t (id INT PRIMARY KEY); REPLACE INTO hostig_dod.t VALUES (1);" \
    || echo "aviso: no se pudieron crear datos de prueba"
fi
errlog=$(find "$data/instances" -name error.log 2>/dev/null | head -1)
log_before=0; [ -n "$errlog" ] && log_before=$(stat -c %s "$errlog")
out=$("$hostig" stop 2>&1); code=$?
wait_until 15 no_servers
backups=$(find "$data/backups" -type f 2>/dev/null | wc -l)
left=$(server_pids)
ports_free=1; port_busy $http_port && ports_free=0; port_busy $db_port && ports_free=0
shutdown_line=0
[ -n "$errlog" ] && tail -c +$((log_before + 1)) "$errlog" | grep -qi "shutdown complete" && shutdown_line=1
if [ $code -eq 0 ] && [ "$backups" -ge 1 ] && [ -z "$left" ] && [ $ports_free = 1 ] && [ $shutdown_line = 1 ]; then
  add 2 "hostig stop" OK "copias: $backups; procesos fuera; puertos libres; línea de apagado en el log"
else
  add 2 "hostig stop" FALLO "código=$code copias=$backups procesos=[$left] puertos_libres=$ports_free apagado_en_log=$shutdown_line $(echo "$out" | tail -2 | tr '\n' ' ')"
fi

# --- 3. puerto ocupado ---------------------------------------------------------
php_cli=$(find "$data/runtimes/php" -maxdepth 3 -type f -name php | head -1)
if [ -z "$php_cli" ]; then
  add 3 "puerto ocupado" FALLO "no hay php en el runtime para ocupar el puerto (¿falló el punto 1?)"
else
  "$php_cli" -n -S "127.0.0.1:$http_port" -t "$results" >/dev/null 2>&1 &
  occupant=$!
  wait_until 10 port_busy $http_port
  out=$("$hostig" start --http-port "$http_port" --db-port "$db_port" 2>&1); code=$?
  sleep 1
  left=$(server_pids)
  kill $occupant 2>/dev/null; wait $occupant 2>/dev/null
  names_occupant=0; echo "$out" | grep -qE "php|$occupant" && names_occupant=1
  suggests=0; echo "$out" | grep -qE "propuesto: 80[89][0-9]" && suggests=1
  if [ $code -ne 0 ] && [ -z "$left" ] && [ $names_occupant = 1 ] && [ $suggests = 1 ]; then
    add 3 "puerto ocupado" OK "no lanza nada; nombra al ocupante y propone otro puerto"
  else
    add 3 "puerto ocupado" FALLO "código=$code procesos=[$left] ocupante=$names_occupant propuesta=$suggests: $(echo "$out" | tail -2 | tr '\n' ' ')"
  fi
fi

# --- 4. cerrar la ventana --------------------------------------------------------
if [ ! -x "$desktop" ] || [ -z "${DISPLAY:-}${WAYLAND_DISPLAY:-}" ]; then
  add 4 "cerrar la ventana" NO-APLICA "sin hostig-desktop en el kit o sin pantalla (DISPLAY/WAYLAND_DISPLAY)"
else
  "$desktop" >"$results/ventana.log" 2>&1 &
  window=$!
  sleep 5
  # La ventana y la CLI hablan con el mismo supervisor: se arranca desde la CLI
  # con la ventana abierta y se comprueba que cerrarla no para nada.
  "$hostig" start --http-port "$http_port" --db-port "$db_port" >/dev/null 2>&1
  if ! wait_until 300 stack_running; then
    add 4 "cerrar la ventana" FALLO "el stack no llegó a arrancar"
  elif ! kill -0 $window 2>/dev/null; then
    add 4 "cerrar la ventana" FALLO "la ventana se cerró sola (ver ventana.log)"
  else
    kill -TERM $window; wait $window 2>/dev/null
    sleep 3
    still=0; stack_running && port_busy $http_port && still=1
    "$hostig" stop >/dev/null 2>&1; code=$?
    wait_until 15 no_servers
    left=$(server_pids)
    if [ $still = 1 ] && [ $code -eq 0 ] && [ -z "$left" ]; then
      add 4 "cerrar la ventana" OK "tras cerrar la ventana seguía en marcha; hostig stop lo paró"
    else
      add 4 "cerrar la ventana" FALLO "seguía_en_marcha=$still stop=$code procesos=[$left]"
    fi
  fi
fi

# --- 5. sin PATH ni escrituras fuera ------------------------------------------
rc_after=$(for f in "${rc_files[@]}"; do [ -f "$f" ] && sha256sum "$f"; done)
# El runner de GitHub escribe sus propios logs en $HOME/actions-runner: no es nuestro.
written=$(find "$HOME" -xdev -type f -newer "$marker" \
  -not -path "$data/*" -not -path "$kit/*" -not -path "$HOME/.cache/*" \
  -not -path "$HOME/actions-runner/*" 2>/dev/null)
echo "$written" > "$results/escrituras-fuera-de-datos.txt"
if [ "$rc_before" != "$rc_after" ] || [ "$PATH" != "$path_before" ]; then
  add 5 "sin PATH ni escrituras fuera" FALLO "cambió un archivo de arranque del shell o el PATH"
elif [ -z "$written" ]; then
  add 5 "sin PATH ni escrituras fuera" OK "arranque del shell y PATH iguales; ninguna escritura en \$HOME fuera de la carpeta de datos"
else
  add 5 "sin PATH ni escrituras fuera" REVISAR "$(echo "$written" | wc -l) archivos en \$HOME fuera de la carpeta de datos (escrituras-fuera-de-datos.txt): $(echo "$written" | head -3 | tr '\n' ' ')"
fi

# --- 6. sistema limpio ----------------------------------------------------------
if [ "${start_ok:-0}" = 1 ]; then
  add 6 "sistema limpio" OK "$system: los runtimes arrancan con las librerías que trae el sistema"
else
  missing=$(grep -rhoE "error while loading shared libraries: [^:]+" "$data/instances" "$data/apache" "$data/php" 2>/dev/null | sort -u | sed 's/.*: //' | tr '\n' ' ')
  if [ -n "$missing" ]; then
    add 6 "sistema limpio" FALLO "$system: faltan librerías del sistema: $missing (el error de hostig start dice qué paquete instalar)"
  else
    add 6 "sistema limpio" FALLO "$system: el punto 1 no pasó"
  fi
fi

# --- Informe -------------------------------------------------------------------
for f in "$data/logs/hostig.log" $(find "$data/instances" "$data/apache" -name '*.log' 2>/dev/null); do
  [ -f "$f" ] && cp "$f" "$results/$(echo "${f#$data/}" | tr '/' '_')"
done
{
  echo "# Definición de hecho de la fase 1b · informe"
  echo
  echo "- Fecha: $(date '+%Y-%m-%d %H:%M:%S')"
  echo "- Sistema: $system ($(uname -r))"
  echo "- Usuario: $(id -un) (uid $(id -u))"
  echo "- Carpeta de datos: $data"
  echo
  echo "| Punto | Prueba | Resultado | Detalle |"
  echo "|---|---|---|---|"
  printf '%s\n' "${report[@]}"
} > "$results/informe.md"
echo
echo "Informe: $results/informe.md"

# Nada se queda en marcha.
"$hostig" stop >/dev/null 2>&1 || true
"$hostig" supervisor stop >/dev/null 2>&1 || true
exit $failed
