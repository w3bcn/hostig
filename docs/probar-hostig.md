# Probar Hostig 0.1 (pre-release)

Hostig levanta Apache, PHP y MariaDB en tu carpeta de usuario. No instala servicios, no toca el PATH y no pide administrador. Esta guía cubre la primera prueba en Windows 10/11 x64 y en Linux x64 (Ubuntu 22.04+, Debian 12+, Fedora 41+). macOS llega en la fase 1c.

## 1. Instalar

Los instaladores están en la [pre-release de GitHub](https://github.com/w3bcn/hostig/releases). `SHA256SUMS.txt` trae la huella de cada archivo.

| Sistema | Archivo | Cómo |
|---|---|---|
| Windows | `Hostig_0.1.2_x64-setup.exe` | Doble clic. Se instala solo para tu usuario en `%LOCALAPPDATA%\Hostig`. Como aún no está firmado, SmartScreen avisa: «Más información» → «Ejecutar de todas formas». |
| Ubuntu / Debian | `Hostig_0.1.2_amd64.deb` | `sudo apt install ./Hostig_0.1.2_amd64.deb` |
| Fedora | `Hostig-0.1.2-1.x86_64.rpm` | `sudo dnf install ./Hostig-0.1.2-1.x86_64.rpm` |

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

## 4. Parar

**Parar** en la ventana, o `hostig stop`. Al parar se hace una copia de la base de datos (`hostig db backups` las lista) y MariaDB se cierra con su propio comando. Cerrar la ventana **no** para los servidores; `hostig stop` los para.

Si apagas o reinicias el equipo con todo en marcha, Hostig para los servicios de forma rápida y ordenada.

## 5. Qué mirar y qué contarnos

- ¿Arrancó a la primera? ¿Cuánto tardó la primera descarga?
- ¿Funciona tu aplicación PHP (WordPress, Laravel…)? Faltan extensiones: dinos cuáles.
- Si algo falla, el mensaje dice qué pasó, por qué y qué hacer. Abre un issue con ese texto y los logs de `logs/` de la carpeta de datos.

`hostig status` muestra el estado de todo. `hostig --help` lista los comandos.

## 6. Desinstalar

- Windows: «Agregar o quitar programas» → Hostig. Para los servidores antes de borrar. Tus datos (`www`, bases de datos, copias) se quedan en `%LOCALAPPDATA%\Hostig`; bórralos a mano si ya no los quieres.
- Debian/Ubuntu: primero `hostig stop` y `hostig supervisor stop`, luego `sudo apt remove hostig`. Fedora: lo mismo, con `sudo dnf remove hostig`. Los datos quedan en `~/.local/share/hostig`.

## Limitaciones conocidas de la 0.1

- Sin HTTPS ni vhosts por proyecto (fase 2).
- Una sola versión de PHP (8.4) y de MariaDB (11.4).
- El instalador de Windows no está firmado.
- macOS todavía no.
