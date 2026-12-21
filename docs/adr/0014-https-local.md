# ADR 0014 — HTTPS local con CA propia y confianza por usuario

- Estado: Aceptado
- Fecha: 2026-12-21
- Modifica: [ADR 0005](0005-proyectos-y-plantillas.md) (SSL local) y [ADR 0006](0006-privilegios.md) (confianza en la CA)

## Contexto

El [ADR 0005](0005-proyectos-y-plantillas.md) prevé una CA en `{datos}/ca/` y deja la confianza al helper elevado del [ADR 0006](0006-privilegios.md). Ese helper no existe todavía. Mientras tanto, los proyectos de `*.localhost` ([ADR 0013](0013-proyectos-por-carpeta.md)) solo tienen HTTP, y WordPress, Laravel y cualquier cookie `Secure` lo notan.

Confiar en una CA no exige administrador en todos los casos:

- **Windows** tiene un almacén «Entidades de certificación raíz de confianza» por usuario. Añadir una raíz ahí no pide elevación: Windows enseña su propio aviso de seguridad y es la persona quien acepta. Chrome y Edge usan ese almacén.
- **Linux**: Chrome y Chromium leen la base NSS del usuario (`~/.pki/nssdb`) y Firefox la de cada perfil. Las dos se escriben como usuario con `certutil` de NSS. El almacén del sistema (`update-ca-certificates`, `trust anchor`) sí pide root.

## Decisión

1. **CA por usuario y máquina**, ECDSA P-256 y 10 años, en `{datos}/ca/hostig-ca.crt`. La clave (`hostig-ca.key`) solo la puede leer el usuario y no sale de esa carpeta.
2. **Name constraints críticas en la CA:** solo puede firmar `localhost` y sus subdominios, `127.0.0.1` y `::1`. Si alguien se llevara la clave, no le serviría para suplantar ningún sitio de internet. Esta es la condición que hace aceptable confiarla sin helper.
3. **Un certificado para todos los sitios** (397 días), con SAN `localhost`, `127.0.0.1`, `::1` y, por proyecto, `<nombre>.localhost` y `*.<nombre>.localhost`. Se regenera cuando cambian los proyectos o le quedan menos de 30 días. Como Apache ya se reinicia al cambiar los proyectos, no hay un paso extra.
4. **Apache con mod_ssl** escucha HTTPS en `127.0.0.1:8443` (rango 8443-8459) con los mismos VirtualHosts que en HTTP. Si el runtime no trae `mod_ssl` o no hay puerto libre, Apache arranca solo con HTTP y la causa queda en el estado (`https_error`). En Linux, el build del CI pasa a llevar `mod_ssl` con OpenSSL 3.5 estática, verificada por SHA-256 y PGP como el resto de fuentes.
5. **Confiar es una acción explícita** de la persona, desde la ventana («Confiar en la CA de Hostig») o con `hostig https trust`. Solo toca los almacenes del usuario: el de Windows o las bases NSS de Chrome y Firefox en Linux. Para el almacén del sistema en Linux, Hostig muestra el comando con `sudo` y no lo ejecuta. `hostig https untrust` (o «Dejar de confiar») lo deshace. El desinstalador no lo hace por su cuenta: el instalador de una versión nueva también pasa por él, y no debe quitar la confianza en cada actualización. La guía pide hacerlo antes de desinstalar.
6. **La ventana abre `https://` solo cuando la CA está confiada.** Así no enseña a la persona a saltarse avisos del navegador, que es lo que pedía el [ADR 0006](0006-privilegios.md).

## Consecuencias

- El helper del [ADR 0006](0006-privilegios.md) ya no es necesario para el HTTPS en `*.localhost`. Sigue siéndolo para `.test`, el archivo hosts y los puertos 80 y 443.
- Firefox en Windows usa su propio almacén. Lee las raíces de Windows si tiene activado `security.enterprise_roots.enabled`; si no, avisará aunque Chrome y Edge confíen.
- Cada usuario de la máquina tiene su propia CA. No hay una CA compartida que proteger.
