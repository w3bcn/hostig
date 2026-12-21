# ADR 0013 — Proyectos por carpeta en `*.localhost`

- Estado: Aceptado
- Fecha: 2026-12-21

## Contexto

El [ADR 0005](0005-proyectos-y-plantillas.md) prevé un `project.toml` por proyecto, con su dominio `.test`, su PHP y su base. Ese `.test` necesita el helper elevado del [ADR 0006](0006-privilegios.md), que todavía no existe. Por otro lado, la forma de trabajar que trae la gente de XAMPP es copiar una carpeta dentro de `htdocs` y abrirla en el navegador.

## Decisión

1. **Un proyecto es una carpeta de `{datos}/www/`.** El nombre de la carpeta es el subdominio: `www/blog/` se sirve en `http://blog.localhost:<puerto>/`, y también sus subdominios (`www.blog.localhost`). `www/default/` sigue siendo el sitio de `127.0.0.1` y de cualquier otro `Host`.
2. **Nombres válidos:** minúsculas, cifras y guiones, como una etiqueta DNS (1 a 63 caracteres, sin guion al principio ni al final). Una carpeta con otro nombre no se publica; la ventana y la CLI la listan como ignorada y dicen por qué.
3. **Raíz web:** si el proyecto tiene `public/index.php` y no tiene `index.php` en su raíz (Laravel, Symfony), Apache sirve `public/`.
4. **`*.localhost` sin helper.** Los navegadores resuelven `*.localhost` a loopback (RFC 6761), así que no se toca el archivo hosts. El `.test` del [ADR 0005](0005-proyectos-y-plantillas.md) llega con el helper.
5. **Un VirtualHost por proyecto, generado.** El vigilante de Apache compara cada segundo la huella de los proyectos (nombre y raíz). Si cambia, regenera `httpd.conf` y reinicia solo Apache. PHP y MariaDB siguen en marcha. Crear una carpeta a mano o desde la ventana publica el proyecto en un segundo, más lo que tarda Apache en arrancar.
6. **Base de datos opcional por proyecto.** Se crea en la MariaDB compartida: base `<nombre>` (con `_` en vez de `-`) y usuario `<nombre>` con todos los privilegios solo sobre esa base, en `127.0.0.1` y `localhost`. La contraseña se guarda en `{datos}/projects/<nombre>.db.toml`, solo legible por el usuario, y nunca dentro de `www/`.

El `project.toml` del [ADR 0005](0005-proyectos-y-plantillas.md) sigue previsto para lo que una carpeta no puede expresar: versión de PHP por proyecto, HTTPS por proyecto y puertos propios. Cuando exista, una carpeta sin manifiesto se comporta como describe este ADR.

## Consecuencias

- Añadir, borrar o renombrar una carpeta reinicia Apache: durante uno o dos segundos las peticiones en curso pueden fallar. En local es aceptable. Una recarga en caliente queda para cuando el reinicio moleste.
- Firefox y Chrome resuelven `*.localhost` sin configuración. Las herramientas de línea de comandos y algunas librerías no lo hacen: para ellas, `curl -H "Host: blog.localhost" http://127.0.0.1:8080/`.
- El primer VirtualHost del puerto sigue siendo `www/default`, así que una URL mal escrita lleva a la página de Hostig y no a otro proyecto.
