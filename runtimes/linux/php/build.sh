#!/usr/bin/env bash
# PHP para Linux x64 con static-php-cli fijado (fase 1b, ADR 0002).
# Uso: build.sh <carpeta_de_trabajo> <carpeta_de_salida>
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
work="$(mkdir -p "$1" && cd "$1" && pwd)"
out="$(mkdir -p "$2" && cd "$2" && pwd)"
spc_version=3.0.0
spc_sha256=13f09880a269adc39a84ee1ebe5f547026004734dbd9535b602f6edcdd0945a1
php_version=8.4.28

cd "$work"
curl -fsSL --retry 4 -o spc.tar.gz \
  "https://github.com/crazywhalecc/static-php-cli/releases/download/${spc_version}/spc-linux-x86_64.tar.gz"
echo "$spc_sha256  spc.tar.gz" | sha256sum -c -
tar -xzf spc.tar.gz
spc="$work/spc"
chmod +x "$spc"
"$spc" --version
"$spc" list || true
"$spc" help build 2>&1 | head -80 || true
"$spc" help download 2>&1 | head -60 || true
