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
php_version=8.4.29
release_build=1
php_sha256=f9b561a9990affaf48d0bec376a6b8c15c3324db0eac178b2a90a31bd285db47
# Gestores de la release de PHP 8.4 (php.net/gpg-keys.php): Saki Takamachi,
# Eric A Mann y Calvin Buckley. Cualquiera de los tres puede firmar una release.
php_signers="0616E93D95AF471243E26761770426E17EBBB3DD AFD8691FDAEDF03BDF6E460563F15A9B715376CA 9D7F99A0CB8F05C8A6958D6256A97AF7600A39A6"
release="php-${php_version}-linux-x86_64"
extensions="bcmath,calendar,ctype,curl,dom,exif,fileinfo,filter,gd,iconv,intl,mbstring,mysqli,mysqlnd,opcache,openssl,pdo,pdo_mysql,pdo_sqlite,phar,session,simplexml,sockets,sodium,sqlite3,tokenizer,xml,xmlreader,xmlwriter,zip,zlib"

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
case " $php_signers " in
  *" ${signer:-ninguna} "*) ;;
  *) echo "firma de PHP no válida (clave: ${signer:-ninguna})" >&2; exit 1 ;;
esac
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
  --with-libs=libjpeg,freetype,libwebp \
  --dl-source-only --dl-no-alt --dl-parallel=4 \
  --with-config-file-path=/hostig-sin-php-ini \
  --with-config-file-scan-dir=/hostig-sin-php-ini \
  --no-interaction -v
# La fuente con la que se compiló sigue siendo la verificada (spc no la sustituyó).
cmp "$used" "php-${php_version}.tar.xz"

ls -la buildroot/bin

# Prefijo.
prefix="$work/stage/$release"
mkdir -p "$prefix/licenses"
cp buildroot/bin/php-cgi buildroot/bin/php-fpm buildroot/bin/php "$prefix/"
"$spc" dump-license --for-extensions="$extensions" --dump-dir="$prefix/licenses" --no-interaction \
  || "$spc" dump-license --dump-dir="$prefix/licenses" --no-interaction
# Qué fuentes se usaron exactamente (auditoría; ADR 0002/0009).
(cd downloads && find . -maxdepth 1 -type f -print0 | sort -z | xargs -0 sha256sum) > "$prefix/licenses/SOURCES.sha256"
cat > "$prefix/HOSTIG-BUILD.txt" <<INFO
PHP $php_version para Linux x86_64 (estático), compilado por el CI de Hostig con
static-php-cli $spc_version (binario oficial, SHA-256 $spc_sha256).
Fuente de PHP: php.net, SHA-256 $php_sha256, firma PGP de $signer.
Resto de dependencias: descargadas por spc solo desde fuente, sin espejos; sus
SHA-256 en licenses/SOURCES.sha256. Licencias en licenses/ (spc dump-license).
SAPIs: php-cgi (el que usa el supervisor), php-fpm y php (CLI).
Extensiones compiladas dentro: $extensions
INFO

# Prueba de humo tras mover el prefijo.
moved="$work/moved/$release"
mkdir -p "$(dirname "$moved")"
cp -a "$prefix" "$moved"
"$moved/php-cgi" -v
"$moved/php" -n -m
"$moved/php" -n -r 'foreach (["mysqli","pdo_mysql","mbstring","openssl","curl","gd","intl","zip","opcache"] as $e) { if (!extension_loaded($e) && !extension_loaded("Zend OPcache")) { fwrite(STDERR, "falta $e\n"); exit(1); } } echo "extensiones OK\n";'
"$moved/php" -n -r '$i = gd_info(); if (empty($i["JPEG Support"]) || empty($i["FreeType Support"])) { fwrite(STDERR, "gd sin JPEG o FreeType\n"); exit(1); } echo "gd OK\n";'
echo '<?php echo "ok-cgi";' | "$moved/php-cgi" -n | grep -q ok-cgi

cd "$work/stage"
tar --owner=0 --group=0 --numeric-owner -czf "$out/$release.tar.gz" "$release"
cd "$out"
sha256sum "$release.tar.gz" | tee "$release.tar.gz.sha256"
