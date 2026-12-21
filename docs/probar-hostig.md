# Probar Hostig 0.2 (pre-release)

Hostig levanta Apache, PHP y MariaDB en tu carpeta de usuario. No instala servicios, no toca el PATH y no pide administrador. Esta guía cubre la primera prueba en Windows 10/11 x64 y en Linux x64 (Ubuntu 22.04+, Debian 12+, Fedora 41+). macOS llega en la fase 1c.

## 1. Instalar

Los instaladores están en la [pre-release de GitHub](https://github.com/w3bcn/hostig/releases). `SHA256SUMS.txt` trae la huella de cada archivo.

| Sistema | Archivo | Cómo |
|---|---|---|
| Windows | `Hostig_0.2.0_x64-setup.exe` | Doble clic. Se instala solo para tu usuario en `%LOCALAPPDATA%\Hostig`. Como aún no está firmado, SmartScreen avisa: «Más información» → «Ejecutar de todas formas». |
| Ubuntu / Debian | `Hostig_0.2.0_amd64.deb` | `sudo apt install ./Hostig_0.2.0_amd64.deb` |
| Fedora | `Hostig-0.2.0-1.x86_64.rpm` | `sudo dnf install ./Hostig-0.2.0-1.x86_64.rpm` |

En Linux, Apache no arranca como root: usa tu usuario normal.

## 2. Arrancar

- **Ventana:** abre «Hostig» desde el menú de inicio o el lanzador de aplicaciones y pulsa **Arrancar**. La primera vez descarga y verifica Apache, PHP y MariaDB, así que tarda unos minutos. Las siguientes, segundos.
- **CLI:** `hostig start`. En Windows, `%LOCALAPPDATA%\Hostig\hostig.exe start`. En Linux, `hostig start`.

Cuando está en marcha:

| Servicio | Dónde |
|---|---|
| Web | http://127.0.0.1:8080/ (página de prueba con la versión de PHP) |
| Health | http://127.0.0.1:8080/__hostig/health |
| MariaDB | `127.0.0.1:3306`, usuario `root`. La contraseña está en `instances/mariadb-11.4/admin.cnf` dentro de la carpeta de datos. |

Si un puerto está ocupado (por ejemplo, por un XAMPP en marcha), Hostig no arranca nada. Dice qué proceso lo ocupa y propone otro puerto.

## 3. Tus proyectos

La carpeta web es `www/default` dentro de la carpeta de datos:

- Windows: `%LOCALAPPDATA%\Hostig\www\default`
- Linux: `~/.local/share/hostig/www/default`

Copia ahí un `.php` y ábrelo en http://127.0.0.1:8080/.

## 3b. Proyectos con dominio propio

Cada carpeta dentro de `www` (menos `default`) es un proyecto con su dirección: `www/blog` se abre en **http://blog.localhost:8080/**. No hace falta tocar nada del sistema: Chrome, Edge y Firefox ya llevan `*.localhost` a tu equipo.

- **Desde la ventana:** escribe un nombre en «Proyectos», marca «Con base de datos» si la necesitas y pulsa **Crear proyecto**. Te enseña la URL y los datos de su base (base, usuario y contraseña propios, no root).
- **A mano:** copia una carpeta dentro de `www`. En un segundo aparece en la lista y ya responde en su dominio.
- **Laravel o Symfony:** si el proyecto tiene `public/index.php`, se sirve esa carpeta.
- **Nombres:** minúsculas, cifras y guiones (`mi-web`). Una carpeta con mayúsculas o espacios no se publica, y la ventana dice cuál y por qué.
- **CLI:** `hostig projects list` y `hostig projects create mi-web --db`.

## 3c. HTTPS

Con Hostig arrancado, cada proyecto responde también en **https://<nombre>.localhost:8443/**.

1. En la ventana, en «HTTPS local», pulsa **Confiar en la CA de Hostig**. En Windows sale un aviso de seguridad: acéptalo. No pide administrador.
2. Cierra y vuelve a abrir el navegador. Desde entonces, «Abrir web» abre la versión https, con candado.

La CA es solo tuya y solo puede firmar nombres `*.localhost`, `127.0.0.1` y `::1`: no sirve para ningún sitio de internet. «Dejar de confiar» (o `hostig https untrust`) la quita. En Linux, «Confiar» la añade a Chrome y Firefox con `certutil` (paquete `libnss3-tools` o `nss-tools`). Para `curl` y el resto del sistema, la ventana te da el comando con `sudo`.

## 4. Parar

**Parar** en la ventana, o `hostig stop`. Al parar se hace una copia de la base de datos (`hostig db backups` las lista) y MariaDB se cierra con su propio comando. Cerrar la ventana **no** para los servidores; `hostig stop` los para.

Si apagas o reinicias el equipo con todo en marcha, Hostig para los servicios de forma rápida y ordenada.

## 5. Qué mirar y qué contarnos

- ¿Arrancó a la primera? ¿Cuánto tardó la primera descarga?
- ¿Funciona tu aplicación PHP (WordPress, Laravel…)? Faltan extensiones: dinos cuáles.
- Si algo falla, el mensaje dice qué pasó, por qué y qué hacer. Abre un issue con ese texto y los logs de `logs/` de la carpeta de datos.

`hostig status` muestra el estado de todo. `hostig --help` lista los comandos.

## 6. Desinstalar

Si confiaste en la CA, pulsa antes «Dejar de confiar» (o `hostig https untrust`).

- Windows: «Agregar o quitar programas» → Hostig. Para los servidores antes de borrar. Tus datos (`www`, bases de datos, copias) se quedan en `%LOCALAPPDATA%\Hostig`; bórralos a mano si ya no los quieres.
- Debian/Ubuntu: primero `hostig stop` y `hostig supervisor stop`, luego `sudo apt remove hostig`. Fedora: lo mismo, con `sudo dnf remove hostig`. Los datos quedan en `~/.local/share/hostig`.

## Limitaciones conocidas de la 0.2

- Una sola versión de PHP (8.4) y de MariaDB (11.4).
- El instalador de Windows no está firmado.
- macOS todavía no.
