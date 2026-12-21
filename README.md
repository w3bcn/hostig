# Hostig

Alternativa libre y multiplataforma a XAMPP: Apache, PHP y MariaDB en local, en tu carpeta de usuario, sin administrador, sin servicios del sistema y sin tocar el PATH.

- **Supervisor** en Rust que descarga y verifica los runtimes (SHA-256 y PGP del publicador), los arranca, vigila y para de forma ordenada, también cuando se apaga el equipo.
- **Proyectos con dominio propio:** cada carpeta de `www/` se sirve en `http://<nombre>.localhost:8080/` y en `https://<nombre>.localhost:8443/`, sin tocar el archivo hosts. Base de datos y usuario propios por proyecto con un clic.
- **HTTPS local de verdad:** una CA propia que solo puede firmar `*.localhost`, que confías para tu usuario sin ser administrador.
- **Ventana** (Tauri) y **CLI** (`hostig`) que hablan con el supervisor por IPC local.
- Windows 10/11 x64 y Linux x64. macOS en camino.

## Probarlo

Descarga el instalador de la [última pre-release](https://github.com/w3bcn/hostig/releases) y sigue [docs/probar-hostig.md](docs/probar-hostig.md).

## Desarrollo

```sh
cargo build -p hostig --bins          # CLI y supervisor
cargo test --workspace
cd apps/desktop && npm ci && npm run tauri dev   # ventana
```

La arquitectura está en [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) y las decisiones en [docs/adr](docs/adr).

## Licencia

Apache-2.0. Los runtimes que descarga Hostig conservan sus licencias: Apache-2.0 (httpd), PHP-3.01 y GPL-2.0 (MariaDB).
