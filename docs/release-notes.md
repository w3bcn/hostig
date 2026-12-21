Primera pre-release de Hostig: Apache, PHP y MariaDB en local, sin administrador, sin servicios y sin tocar el PATH. Es para probar; puede romperse.

**Instalar:** Windows → `Hostig_*_x64-setup.exe` (por usuario, sin firmar todavía: SmartScreen avisa). Ubuntu/Debian → `.deb`. Fedora → `.rpm`.

**Primer arranque:** abre Hostig y pulsa Arrancar (o `hostig start`). La primera vez descarga y verifica Apache 2.4, PHP 8.4 y MariaDB 11.4. Después: http://127.0.0.1:8080/

Guía completa de prueba: [docs/probar-hostig.md](https://github.com/w3bcn/hostig/blob/main/docs/probar-hostig.md). `SHA256SUMS.txt` trae las huellas de los instaladores.
