#!/usr/bin/env bash
# PHP para Linux x64 con static-php-cli fijado (fase 1b, ADR 0002).
#
# - static-php-cli 3.0.0, binario oficial fijado por SHA-256.
# - Fuente de PHP de php.net verificado por nosotros (SHA-256 fijado + firma PGP
#   del gestor de la release) y pasado a spc como fuente local: spc no lo descarga.
# - Resto de dependencias: spc solo desde fuente (--dl-source-only), sin espejos
#   alternativos (--dl-no-alt). Se archiva su lista de descargas y dump-license.
# - Salen php-cgi (el que usa hoy el supervisor, igual que en Windows), php-fpm y
#   php (CLI), estáticos.
#
# Uso: build.sh <carpeta_de_trabajo> <carpeta_de_salida>
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
work="$(mkdir -p "$1" && cd "$1" && pwd)"
out="$(mkdir -p "$2" && cd "$2" && pwd)"
spc_version=3.0.0
spc_sha256=13f09880a269adc39a84ee1ebe5f547026004734dbd9535b602f6edcdd0945a1
php_version=8.4.28
php_sha256=0c8ec360e5dd8154f270b2fd50cd44ecc824e6ee39c85f911312b80d4daecd72
# Saki Takamachi, gestora de la release de PHP 8.4 (php.net/gpg-keys.php).
php_signer=0616E93D95AF471243E26761770426E17EBBB3DD
release="php-${php_version}-linux-x86_64"
extensions="bcmath,calendar,ctype,curl,dom,exif,fileinfo,filter,gd,iconv,mbstring,mysqli,mysqlnd,opcache,openssl,pdo,pdo_mysql,pdo_sqlite,phar,session,simplexml,sockets,sodium,sqlite3,tokenizer,xml,xmlreader,xmlwriter,zip,zlib"

cd "$work"
curl -fsSL --retry 4 -o spc.tar.gz \
  "https://github.com/crazywhalecc/static-php-cli/releases/download/${spc_version}/spc-linux-x86_64.tar.gz"
echo "$spc_sha256  spc.tar.gz" | sha256sum -c -
tar -xzf spc.tar.gz
spc="$work/spc"
chmod +x "$spc"

# Fuente de PHP verificado.
curl -fsSL --retry 4 -o "php-${php_version}.tar.xz" "https://www.php.net/distributions/php-${php_version}.tar.xz"
curl -fsSL --retry 4 -o "php-${php_version}.tar.xz.asc" "https://www.php.net/distributions/php-${php_version}.tar.xz.asc"
echo "$php_sha256  php-${php_version}.tar.xz" | sha256sum -c -
export GNUPGHOME="$(mktemp -d)"
curl -fsSL --retry 4 https://www.php.net/distributions/php-keyring.gpg | gpg --batch --import 2>/dev/null
status=$(gpg --batch --status-fd 1 --verify "php-${php_version}.tar.xz.asc" "php-${php_version}.tar.xz" 2>/dev/null || true)
echo "$status" | grep -E "GOODSIG|VALIDSIG"
signer=$(echo "$status" | awk '$2 == "VALIDSIG" { print $NF }')
[ "$signer" = "$php_signer" ] || { echo "firma de PHP no válida (clave: ${signer:-ninguna})" >&2; exit 1; }
echo "firma válida de $signer"
# Descargas de spc: solo fuentes, sin espejos alternativos. php-src desde la misma
# URL de php.net; antes de compilar se exige que el archivo que va a usar spc sea
# byte a byte el que acabamos de verificar.
"$spc" doctor --auto-fix || true
"$spc" download --for-extensions="$extensions" \
  --with-php="${php_version%.*}" \
  --custom-url="php-src:https://www.php.net/distributions/php-${php_version}.tar.xz" \
  --source-only --no-alt --parallel=4 --retry=4 --no-interaction
used=$(find downloads -maxdepth 2 -type f -name "php-${php_version}.tar.xz" | head -1)
[ -n "$used" ] || { echo "spc no descargó php-${php_version}.tar.xz" >&2; ls -la downloads >&2; exit 1; }
echo "$php_sha256  $used" | sha256sum -c -
cmp "$used" "php-${php_version}.tar.xz"

"$spc" build:php "$extensions" \
  --build-cgi --build-fpm --build-cli \
  --dl-source-only --dl-no-alt --dl-parallel=4 \
  --with-config-file-path=/hostig-sin-php-ini \
  --with-config-file-scan-dir=/hostig-sin-php-ini \
  --no-interaction -v
# La fuente con la que se compiló sigue siendo la verificada (spc no la sustituyó).
cmp "$used" "php-${php_version}.tar.xz"

ls -la buildroot/bin
