# Prueba de la fase 1 en Windows Sandbox

Este kit comprueba los seis puntos de la definición de hecho de la fase 1 (`docs/ARCHITECTURE.md`) en una máquina limpia, sin el redistribuible de Visual C++.

## Requisitos

- Windows 10/11 Pro o Enterprise con **Windows Sandbox** activado: *Activar o desactivar las características de Windows* → *Espacio aislado de Windows*.
- Conexión a internet. La prueba descarga Apache, PHP y MariaDB del catálogo.

## Pasos

1. Descarga el artefacto `hostig-sandbox-kit` de la última ejecución del workflow **sandbox-kit** en GitHub Actions.
2. Descomprímelo en `C:\hostig-sandbox`. Si usas otra carpeta, cambia `HostFolder` en `hostig-dod.wsb`.
3. Haz doble clic en `hostig-dod.wsb`. Se abre el Sandbox y, al iniciar sesión, una consola ejecuta `dod.ps1`.
4. Punto 4: el guion abre la ventana de Hostig y pulsa **Arrancar** por automatización. Si no lo consigue, te lo dice en la consola: púlsalo tú en la ventana.
5. Al terminar, el informe queda en `C:\hostig-sandbox\resultados\<fecha>\informe.md`, en tu equipo y no solo en el Sandbox. Junto a él están los logs, la consola y la lista de escrituras fuera de la carpeta de datos.

Cerrar el Sandbox lo borra todo menos `resultados`.

## Cómo leer el informe

| Resultado | Significado |
|---|---|
| OK | El punto se cumple. |
| FALLO | No se cumple. El detalle dice por qué. |
| REVISAR | Hace falta ojo humano. Por ejemplo, archivos escritos fuera de la carpeta de datos que pueden ser del propio Windows. |
| NO-APLICA | No se pudo evaluar en este entorno. |

La sesión del Sandbox es de administrador. El punto 5 no demuestra por sí solo que no haga falta: lo cubren el diseño (todo va dentro de la carpeta de datos, sin servicios ni registro) y la ausencia de avisos de UAC.

## Mediciones manuales del ADR 0011 (apagado)

No se automatizan. Su procedimiento está en `docs/fase1-bloque5b-apagado.md`, sección «Pendiente para el bloque 6».
