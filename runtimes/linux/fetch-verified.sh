#!/usr/bin/env bash
# Descarga una fuente de sources.txt y la verifica: SHA-256 fijado + firma PGP de la
# clave fijada (huella de la clave primaria). Falla si cualquiera de las dos no cuadra.
# Uso: fetch-verified.sh <nombre> <carpeta_destino>
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
name="$1"; dest="$2"
line=$(awk -v n="$name" '$1 == n { print }' "$here/sources.txt")
[ -n "$line" ] || { echo "no está en sources.txt: $name" >&2; exit 1; }
read -r _ url sha sig_url fpr <<<"$line"
mkdir -p "$dest"
cd "$dest"
curl -fsSL --retry 4 --retry-delay 10 -o "$name" "$url"
curl -fsSL --retry 4 --retry-delay 10 -o "$name.sig" "$sig_url"
echo "$sha  $name" | sha256sum -c -
# La ASF y OpenSSL publican <archivo>.sha256 al lado: tiene que decir lo mismo que el fijado.
case "$url" in
  https://archive.apache.org/*|https://downloads.apache.org/*|https://github.com/openssl/openssl/releases/*)
    published=$(curl -fsSL --retry 4 --retry-delay 10 "$url.sha256" | grep -oiE '[0-9a-f]{64}' | head -1 | tr 'A-F' 'a-f')
    [ "$published" = "$sha" ] || { echo "el .sha256 del publicador ($published) no coincide con el fijado ($sha): $name" >&2; exit 1; }
    echo "coincide con el .sha256 del publicador: $name"
    ;;
esac
export GNUPGHOME="${GNUPGHOME:-$(mktemp -d)}"
gpg --batch --quiet --keyserver hkps://keyserver.ubuntu.com --recv-keys "$fpr" \
  || gpg --batch --quiet --keyserver hkps://keys.openpgp.org --recv-keys "$fpr"
status=$(gpg --batch --status-fd 1 --verify "$name.sig" "$name" 2>/dev/null || true)
# VALIDSIG <huella_subclave> ... <huella_primaria>: la última columna es la primaria.
if echo "$status" | awk '$2 == "VALIDSIG" { print $NF }' | grep -qx "$fpr"; then
  echo "firma válida de $fpr: $name"
else
  echo "FIRMA NO VÁLIDA para $name (se esperaba $fpr)" >&2
  echo "$status" >&2
  exit 1
fi
