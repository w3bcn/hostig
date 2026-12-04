//! Ventana mínima de la fase 1: estado, arrancar, parar y última causa.
//!
//! La ventana no gestiona procesos. Habla con `hostig-supervisor` por el mismo IPC
//! que la CLI y, si el supervisor no está en marcha, lo levanta con
//! `hostig supervisor start` (la CLI que va junto a este ejecutable). Así el
//! supervisor queda separado de la ventana: cerrarla deja los servidores en marcha
//! (definición de hecho, punto 4).

use std::path::PathBuf;
use std::process::Command;

use hostig_ipc::{Client, ClientError, Layout};
use serde::Serialize;
use serde_json::{json, Value};

/// Error que ve la ventana: qué pasó, por qué y qué hacer.
#[derive(Debug, Serialize)]
pub struct UiError {
    message: String,
    cause: String,
    action: String,
}

impl UiError {
    fn new(
        message: impl Into<String>,
        cause: impl Into<String>,
        action: impl Into<String>,
    ) -> Self {
        Self {
            message: message.into(),
            cause: cause.into(),
            action: action.into(),
        }
    }
}

impl From<ClientError> for UiError {
    fn from(error: ClientError) -> Self {
        match error {
            ClientError::Rejected {
                message,
                cause,
                action,
            } => Self::new(message, cause, action),
            ClientError::Io(error) => Self::new(
                "no se pudo hablar con el supervisor",
                error.to_string(),
                "pulsa Arrancar para levantarlo, o usa hostig supervisor start",
            ),
        }
    }
}

type UiResult = Result<Value, UiError>;

fn layout() -> Result<Layout, UiError> {
    Layout::from_env().map_err(|error| {
        UiError::new(
            "no se encontró la carpeta de datos",
            error.to_string(),
            "revisa HOSTIG_DATA_DIR",
        )
    })
}

/// La CLI `hostig` junto a este ejecutable, o la de `HOSTIG_CLI`.
fn cli_path() -> Result<PathBuf, UiError> {
    if let Some(path) = std::env::var_os("HOSTIG_CLI") {
        return Ok(PathBuf::from(path));
    }
    let name = if cfg!(windows) {
        "hostig.exe"
    } else {
        "hostig"
    };
    let path = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join(name)))
        .filter(|path| path.is_file());
    path.ok_or_else(|| {
        UiError::new(
            "no se encontró la CLI de Hostig",
            format!("falta {name} junto a la aplicación"),
            "copia hostig y hostig-supervisor en la misma carpeta que la aplicación",
        )
    })
}

fn ensure_supervisor(layout: &Layout) -> Result<(), UiError> {
    if Client::status(layout).is_ok() {
        return Ok(());
    }
    let mut command = Command::new(cli_path()?);
    command.args(["supervisor", "start"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let output = command.output().map_err(|error| {
        UiError::new(
            "no se pudo lanzar la CLI de Hostig",
            error.to_string(),
            "comprueba que hostig está junto a la aplicación",
        )
    })?;
    if output.status.success() {
        return Ok(());
    }
    // La CLI escribe en stderr una línea JSON con cause y action.
    let stderr = String::from_utf8_lossy(&output.stderr);
    let detail = stderr
        .lines()
        .rev()
        .find_map(|line| serde_json::from_str::<Value>(line).ok());
    let field = |key: &str| {
        detail
            .as_ref()
            .and_then(|value| value.get(key))
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    Err(UiError::new(
        "el supervisor no arrancó",
        field("cause").unwrap_or_else(|| stderr.trim().to_string()),
        field("action").unwrap_or_else(|| "mira el log en la carpeta de datos".into()),
    ))
}

fn blocking_estado() -> UiResult {
    let layout = layout()?;
    let supervisor = match Client::status(&layout) {
        Ok(status) => status,
        Err(_) => {
            return Ok(json!({
                "supervisor": { "running": false },
                "stack": Value::Null,
            }))
        }
    };
    let stack = Client::call(&layout, "stack.status", json!({}))?;
    Ok(json!({
        "supervisor": { "running": supervisor.running, "pid": supervisor.pid },
        "stack": stack,
    }))
}

fn blocking_arrancar() -> UiResult {
    let layout = layout()?;
    ensure_supervisor(&layout)?;
    Ok(Client::call(&layout, "stack.start", json!({}))?)
}

fn blocking_parar() -> UiResult {
    let layout = layout()?;
    if Client::status(&layout).is_err() {
        return Err(UiError::new(
            "no hay nada que parar",
            "el supervisor no está en marcha",
            "si quedó algún servidor suelto, arranca y para de nuevo",
        ));
    }
    // Parada normal: vuelca si toca (ADR 0007). La parada sin volcado exige
    // confirmación escrita y se queda en la CLI.
    Ok(Client::call(&layout, "stack.stop", json!({}))?)
}

fn blocking_trabajo(job_id: String) -> UiResult {
    let layout = layout()?;
    Ok(Client::call(
        &layout,
        "stack.job",
        json!({ "job_id": job_id }),
    )?)
}

async fn off_ui<F>(work: F) -> UiResult
where
    F: FnOnce() -> UiResult + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(work)
        .await
        .unwrap_or_else(|error| {
            Err(UiError::new(
                "fallo interno de la ventana",
                error.to_string(),
                "vuelve a intentarlo",
            ))
        })
}

#[tauri::command]
async fn estado() -> UiResult {
    off_ui(blocking_estado).await
}

#[tauri::command]
async fn arrancar() -> UiResult {
    off_ui(blocking_arrancar).await
}

#[tauri::command]
async fn parar() -> UiResult {
    off_ui(blocking_parar).await
}

#[tauri::command]
async fn trabajo(job_id: String) -> UiResult {
    off_ui(move || blocking_trabajo(job_id)).await
}

/// Carpeta de datos del WebView dentro de la carpeta de datos de Hostig, para no
/// escribir fuera de ella (definición de hecho, punto 5). Sin esto, WebView2 usa
/// `%LOCALAPPDATA%\dev.hostig.app`.
fn webview_data_dir() -> Option<PathBuf> {
    Layout::from_env()
        .ok()
        .map(|layout| layout.data_dir.join("ventana"))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![estado, arrancar, parar, trabajo])
        .setup(|app| {
            let mut builder = tauri::WebviewWindowBuilder::new(
                app,
                "main",
                tauri::WebviewUrl::App("index.html".into()),
            )
            .title("Hostig")
            .inner_size(960.0, 640.0)
            .min_inner_size(720.0, 480.0);
            if let Some(dir) = webview_data_dir() {
                builder = builder.data_directory(dir);
            }
            // Sin GPU: la ventana es texto y botones, y así WebView2 no deja caché
            // de shaders en %LOCALAPPDATA%\D3DSCache, fuera de la carpeta de datos
            // (definición de hecho, punto 5). Se mantienen los valores por defecto
            // de wry.
            #[cfg(windows)]
            {
                builder = builder.additional_browser_args(
                    "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection \
                     --disable-gpu --disable-gpu-shader-disk-cache",
                );
            }
            builder.build()?;
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running Hostig");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estado_sin_supervisor_no_falla() {
        let tmp = std::env::temp_dir().join(format!("hostig-ventana-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        std::env::set_var("HOSTIG_DATA_DIR", &tmp);
        let value = blocking_estado().map_err(|e| e.message).unwrap();
        assert_eq!(value["supervisor"]["running"], false);
        assert!(value["stack"].is_null());
        let error = blocking_parar().unwrap_err();
        assert_eq!(error.message, "no hay nada que parar");
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
