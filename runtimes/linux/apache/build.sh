#!/usr/bin/env bash
# Compila Apache httpd para Linux x64 en un prefijo reubicable (fase 1b, ADR 0002).
#
# - Fuentes oficiales verificadas (SHA-256 + PGP) con ../fetch-verified.sh.
# - APR y APR-util dentro del prefijo (--with-included-apr); PCRE2 y expat
#   estáticos. Sin mod_ssl ni mod_http2 (servidor local por HTTP; ADR 0004).
# - Rutas de librerías relativas: RPATH $ORIGIN/../lib en binarios y módulos,
#   así el prefijo funciona desde cualquier carpeta de datos.
# - Pensado para el contenedor manylinux_2_28 (glibc 2.28) del workflow.
#
# Uso: build.sh <carpeta_de_trabajo> <carpeta_de_salida>
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
work="$(mkdir -p "$1" && cd "$1" && pwd)"
out="$(mkdir -p "$2" && cd "$2" && pwd)"
version=2.4.72
# Sube cuando cambia el build y no la versión (2: mod_ssl con OpenSSL).
release_build=2
release="httpd-${version}-linux-x86_64"
prefix="$work/stage/$release"
deps="$work/deps"
jobs="$(nproc)"

fetch() { "$here/../fetch-verified.sh" "$1" "$work/src"; }
openssl=openssl-3.5.10
for f in httpd-${version}.tar.gz ${openssl}.tar.gz apr-1.7.6.tar.bz2 apr-util-1.6.6.tar.bz2 pcre2-10.49.tar.bz2 expat-2.11.0.tar.bz2; do
  fetch "$f"
done

cd "$work/src"
for f in *.tar.bz2; do tar -xjf "$f"; done
for f in *.tar.gz; do tar -xzf "$f"; done

export CFLAGS="-O2 -fPIC"
# PCRE2 y expat, estáticos y con PIC, en una carpeta aparte (no viajan en el prefijo).
(cd pcre2-10.49 && ./configure --prefix="$deps" --disable-shared --enable-static --enable-jit \
  && make -j"$jobs" && make install)
(cd expat-2.11.0 && ./configure --prefix="$deps" --disable-shared --enable-static \
  --without-docbook --without-examples --without-tests && make -j"$jobs" && make install)

# OpenSSL estática y con PIC: va dentro de mod_ssl.so (no viaja libssl aparte).
(cd "$openssl" && ./Configure linux-x86_64 no-shared no-tests no-docs no-apps -fPIC \
  --prefix="$deps" --libdir=lib && make -j"$jobs" && make install_sw)

# APR y APR-util dentro del árbol de httpd (--with-included-apr).
rm -rf "httpd-${version}/srclib/apr" "httpd-${version}/srclib/apr-util"
mv apr-1.7.6 "httpd-${version}/srclib/apr"
mv apr-util-1.6.6 "httpd-${version}/srclib/apr-util"

cd "httpd-${version}"
./configure \
  --prefix="$prefix" \
  --with-included-apr \
  --with-pcre="$deps/bin/pcre2-config" \
  --with-expat="$deps" \
  --with-mpm=event \
  --enable-mods-shared=most \
  --enable-proxy --enable-proxy-fcgi --enable-proxy-balancer \
  --enable-slotmem-shm --enable-lbmethod-byrequests \
  --enable-rewrite --enable-headers --enable-expires --enable-deflate \
  --enable-ssl=shared --with-ssl="$deps" \
  --disable-md --disable-http2 --disable-proxy-http2 \
  --disable-brotli --disable-proxy-html --disable-xml2enc --disable-lua \
  --disable-ldap --disable-authnz-ldap
make -j"$jobs"
make install

# Lo que no hace falta en tiempo de ejecución.
rm -rf "$prefix/manual" "$prefix/man" "$prefix/include" "$prefix/build" \
  "$prefix/cgi-bin" "$prefix/htdocs" "$prefix/icons" "$prefix/logs" \
  "$prefix/lib/pkgconfig" "$prefix/lib"/*.la "$prefix/lib"/*.a "$prefix/lib"/*.exp
rm -f "$prefix/bin/apxs" "$prefix/bin/dbmmanage" "$prefix/bin/envvars-std"

# RPATH relativo en todo lo que enlace con libapr*.
for f in "$prefix"/bin/* "$prefix"/modules/*.so "$prefix"/lib/*.so*; do
  if [ -f "$f" ] && [ ! -L "$f" ] && readelf -h "$f" >/dev/null 2>&1; then
    patchelf --set-rpath '$ORIGIN/../lib' "$f"
  fi
done

# Licencias de terceros (ADR 0009).
mkdir -p "$prefix/licenses"
cp LICENSE "$prefix/licenses/httpd-LICENSE"
cp NOTICE "$prefix/licenses/httpd-NOTICE"
cp srclib/apr/LICENSE "$prefix/licenses/apr-LICENSE"
cp srclib/apr/NOTICE "$prefix/licenses/apr-NOTICE"
cp srclib/apr-util/LICENSE "$prefix/licenses/apr-util-LICENSE"
cp srclib/apr-util/NOTICE "$prefix/licenses/apr-util-NOTICE"
cp "$work/src/pcre2-10.49/LICENCE.md" "$prefix/licenses/pcre2-LICENCE.md" 2>/dev/null \
  || cp "$work/src/pcre2-10.49/LICENCE" "$prefix/licenses/pcre2-LICENCE"
cp "$work/src/expat-2.11.0/COPYING" "$prefix/licenses/expat-COPYING"
cp "$work/src/$openssl/LICENSE.txt" "$prefix/licenses/openssl-LICENSE.txt"
cp "$here/../sources.txt" "$prefix/licenses/SOURCES.txt"
cat > "$prefix/HOSTIG-BUILD.txt" <<INFO
Apache httpd $version para Linux x86_64, compilado por el CI de Hostig desde el
fuente oficial de la ASF (verificado por SHA-256 y PGP; ver licenses/SOURCES.txt).
APR 1.7.6 y APR-util 1.6.6 incluidos; PCRE2 10.49 y expat 2.11.0 enlazados estáticos.
mod_ssl con OpenSSL 3.5.10 estática. Sin mod_md ni mod_http2. MPM event. glibc mínima: la del contenedor de
compilación ($(ldd --version | head -1)).
INFO

# Prueba de humo: el prefijo funciona tras moverlo de sitio.
moved="$work/moved/$release"
mkdir -p "$(dirname "$moved")"
cp -a "$prefix" "$moved"
"$moved/bin/httpd" -v
# MPM event y lo esencial van compilados dentro (no como .so).
"$moved/bin/httpd" -l
if ldd "$moved/bin/httpd" "$moved"/modules/*.so | grep -q "not found"; then
  ldd "$moved/bin/httpd" "$moved"/modules/*.so | grep -B3 "not found"
  echo "faltan librerías" >&2; exit 1
fi
cat > "$work/smoke.conf" <<CONF
ServerRoot "$moved"
Listen 127.0.0.1:18080
<IfModule !unixd_module>
LoadModule unixd_module modules/mod_unixd.so
</IfModule>
<IfModule !authz_core_module>
LoadModule authz_core_module modules/mod_authz_core.so
</IfModule>
LoadModule proxy_module modules/mod_proxy.so
LoadModule proxy_fcgi_module modules/mod_proxy_fcgi.so
LoadModule proxy_balancer_module modules/mod_proxy_balancer.so
LoadModule slotmem_shm_module modules/mod_slotmem_shm.so
LoadModule lbmethod_byrequests_module modules/mod_lbmethod_byrequests.so
LoadModule rewrite_module modules/mod_rewrite.so
LoadModule headers_module modules/mod_headers.so
LoadModule dir_module modules/mod_dir.so
LoadModule mime_module modules/mod_mime.so
LoadModule log_config_module modules/mod_log_config.so
LoadModule setenvif_module modules/mod_setenvif.so
LoadModule alias_module modules/mod_alias.so
LoadModule ssl_module modules/mod_ssl.so
ServerName localhost
DocumentRoot "$work"
PidFile "$work/smoke.pid"
ErrorLog "$work/smoke-error.log"
CONF
"$moved/bin/httpd" -t -f "$work/smoke.conf"

# Paquete.
cd "$work/stage"
tar --owner=0 --group=0 --numeric-owner -czf "$out/$release.tar.gz" "$release"
cd "$out"
sha256sum "$release.tar.gz" | tee "$release.tar.gz.sha256"
