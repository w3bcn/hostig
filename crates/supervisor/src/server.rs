use std::io::Read;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use hostig_backup::WITHOUT_BACKUP_CONFIRM;
use hostig_ipc::{
    connect_raw, error_response, listen, load_or_create_token, protocol_success, read_frame,
    tokens_match, write_frame, ByteStream, FrameError, Layout, Listener, MAX_FRAME_LEN,
    PROTOCOL_VERSION,
};
use hostig_processes::apache::ApacheService;
use hostig_processes::mariadb::{DbService, StartRequest, StopOptions, DEFAULT_MARIADB_VERSION};
use hostig_processes::php::PhpService;
use hostig_processes::{StackService, StackStartRequest};
use hostig_runtimes::{clean_tmp_runtimes, RuntimeService};
use serde_json::{json, Value};

use crate::lock::Lock;
use crate::log::Logger;
use crate::os_events;

/// Tiempo máximo de inactividad por conexión (mensaje o cierre).
const SESSION_IDLE: Duration = Duration::from_secs(5);
/// Tope de sesiones concurrentes para no agotar hilos.
const MAX_SESSIONS: usize = 32;

struct Services {
    runtimes: Arc<RuntimeService>,
    db: Arc<DbService>,
    stack: Arc<StackService>,
}

pub fn serve(layout: &Layout, log: &Logger, _lock: Lock) -> std::io::Result<()> {
    // Antes de crear ningún hilo: en Unix, SIGTERM queda para el hilo de avisos.
    if let Err(error) = os_events::prepare() {
        log.error(
            "apagado",
            "no se pudo preparar la escucha de SIGTERM",
            &error.to_string(),
            "el apagado del sistema no tendrá parada rápida; usa hostig stop antes de apagar",
        );
    }
    let token = load_or_create_token(&layout.token_path)?;
    std::fs::write(layout.pid_path.as_path(), std::process::id().to_string())?;
    match clean_tmp_runtimes(&layout.data_dir) {
        Ok(0) => {}
        Ok(n) => log.info("runtimes", &format!("limpiados {n} restos en tmp/runtimes")),
        Err(error) => log.error(
            "runtimes",
            "no se pudo limpiar tmp/runtimes",
            &error.to_string(),
            "borra a mano {datos}/tmp/runtimes si queda basura de una instalación cortada",
        ),
    }
    let runtimes = match RuntimeService::with_embedded(&layout.data_dir) {
        Ok(service) => Arc::new(service),
        Err(error) => {
            log.error(
                "runtimes",
                "no se pudo cargar el catálogo",
                &error.cause,
                &error.action,
            );
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                error.to_string(),
            ));
        }
    };
    let db = match DbService::with_embedded(&layout.data_dir) {
        Ok(service) => Arc::new(service),
        Err(error) => {
            log.error("processes", &error.message, &error.cause, &error.action);
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                error.to_string(),
            ));
        }
    };
    let php = match PhpService::with_embedded(&layout.data_dir) {
        Ok(service) => Arc::new(service),
        Err(error) => {
            log.error("processes", &error.message, &error.cause, &error.action);
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                error.to_string(),
            ));
        }
    };
    let apache = match ApacheService::with_embedded(&layout.data_dir) {
        Ok(service) => Arc::new(service),
        Err(error) => {
            log.error("processes", &error.message, &error.cause, &error.action);
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                error.to_string(),
            ));
        }
    };
    let stack = Arc::new(
        StackService::new(layout.data_dir.clone(), Arc::clone(&db), php, apache)
            .with_runtimes(Arc::clone(&runtimes)),
    );
    let listener = listen(layout)?;
    log.info(
        "supervisor",
        &format!("supervisor en marcha, pid {}", std::process::id()),
    );
    let shutdown = Arc::new(AtomicBool::new(false));
    let events = os_events::SystemEvents::new(
        Arc::clone(&stack),
        log.clone(),
        Arc::clone(&shutdown),
        layout.clone(),
    );
    if let Err(error) = os_events::install(events) {
        log.error(
            "apagado",
            "no se pudo instalar la escucha del apagado del sistema",
            &error.to_string(),
            "el supervisor sigue en marcha; usa hostig stop antes de apagar el equipo",
        );
    }
    let active = Arc::new(AtomicUsize::new(0));
    let services = Services {
        runtimes,
        db,
        stack,
    };
    let result = accept_loop(
        &listener, layout, &token, log, &shutdown, &active, &services,
    );
    wait_for_sessions(&active, Duration::from_secs(6));
    let _ = std::fs::remove_file(&layout.pid_path);
    if let hostig_ipc::Endpoint::Unix(path) = &layout.endpoint {
        let _ = std::fs::remove_file(path);
    }
    log.info("supervisor", "supervisor detenido");
    result
}

fn accept_loop(
    listener: &Listener,
    layout: &Layout,
    token: &str,
    log: &Logger,
    shutdown: &Arc<AtomicBool>,
    active: &Arc<AtomicUsize>,
    services: &Services,
) -> std::io::Result<()> {
    let token = Arc::new(token.to_string());
    let log = log.clone();
    loop {
        if shutdown.load(Ordering::SeqCst) {
            return Ok(());
        }
        let accepted = listener.accept()?;
        if shutdown.load(Ordering::SeqCst) {
            return Ok(());
        }
        if !accepted.same_user {
            log.error(
                "ipc",
                "conexión cerrada",
                "el peer no es el usuario que arrancó el supervisor",
                "usa la CLI o la aplicación del mismo usuario",
            );
            continue;
        }
        if active.load(Ordering::SeqCst) >= MAX_SESSIONS {
            log.error(
                "ipc",
                "conexión rechazada",
                "hay demasiadas conexiones simultáneas",
                "espera a que terminen otras peticiones o reinicia el supervisor",
            );
            continue;
        }
        let stream = accepted.stream;
        let token = Arc::clone(&token);
        let log = log.clone();
        let shutdown = Arc::clone(shutdown);
        let active = Arc::clone(active);
        let runtimes = Arc::clone(&services.runtimes);
        let db = Arc::clone(&services.db);
        let stack = Arc::clone(&services.stack);
        let wake_layout = layout.clone();
        active.fetch_add(1, Ordering::SeqCst);
        std::thread::spawn(move || {
            let outcome = session(stream, &token, &log, &shutdown, &runtimes, &db, &stack);
            if shutdown.load(Ordering::SeqCst) {
                wake_accept(&wake_layout);
            }
            if let Err(error) = outcome {
                if !is_timeout(&error) && !closed(&error) {
                    log.error(
                        "ipc",
                        "la sesión terminó con error",
                        &error.to_string(),
                        "el supervisor sigue en marcha; reintenta la conexión",
                    );
                }
            }
            active.fetch_sub(1, Ordering::SeqCst);
        });
    }
}

fn wake_accept(layout: &Layout) {
    let _ = connect_raw(layout);
}

fn wait_for_sessions(active: &AtomicUsize, budget: Duration) {
    let deadline = std::time::Instant::now() + budget;
    while active.load(Ordering::SeqCst) > 0 && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Una conexión, una llamada. El cliente cierra después de leer la respuesta.
fn session(
    mut stream: Box<dyn ByteStream>,
    token: &str,
    log: &Logger,
    shutdown: &AtomicBool,
    runtimes: &RuntimeService,
    db: &Arc<DbService>,
    stack: &Arc<StackService>,
) -> std::io::Result<()> {
    let first = match read_frame_timed(&mut stream, log, "el cliente no envió su mensaje a tiempo")
    {
        Ok(bytes) => bytes,
        Err(FrameError::TooLarge(len)) => {
            reject_large(&mut stream, log, None, len);
            return wait_for_close_timed(&mut stream, log);
        }
        Err(FrameError::Io(error)) if is_timeout(&error) || closed(&error) => return Ok(()),
        Err(FrameError::Io(error)) => return Err(error),
    };
    let request = parse(&first)?;
    let id = request_id(&request);
    let protocol = request
        .pointer("/params/protocol")
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    if protocol != PROTOCOL_VERSION {
        let cause = format!(
            "el cliente habla la versión {protocol} y este supervisor la {PROTOCOL_VERSION}"
        );
        let action = "actualiza Hostig para que los dos usen la misma versión del protocolo";
        log.error("ipc", "handshake rechazado", &cause, action);
        reply_error(
            &mut stream,
            id,
            -32000,
            "versión de protocolo incompatible",
            &cause,
            action,
        )?;
        return wait_for_close_timed(&mut stream, log);
    }
    let got = request
        .pointer("/params/token")
        .and_then(Value::as_str)
        .unwrap_or("");
    if !tokens_match(token, got) {
        let cause = "el testigo no coincide con auth.token";
        let action = "borra el testigo que guardó el cliente y vuelve a conectar";
        log.error("ipc", "handshake rechazado", cause, action);
        reply_error(&mut stream, id, -32001, "testigo rechazado", cause, action)?;
        return wait_for_close_timed(&mut stream, log);
    }
    let method = request_method(&request);
    if stack.is_closing() && matches!(method, "db.start" | "stack.start") {
        let cause = "el supervisor está en la parada rápida del apagado o del cierre de sesión";
        let action = "vuelve a arrancar cuando el equipo se haya reiniciado";
        log.error("apagado", "arranque rechazado", cause, action);
        reply_error(
            &mut stream,
            id,
            -32000,
            "el sistema se está apagando",
            cause,
            action,
        )?;
        return wait_for_close_timed(&mut stream, log);
    }
    match method {
        "handshake" => {
            write_frame(&mut stream, &protocol_success(id, json!({ "ok": true })))?;
        }
        "status" => {
            let body = protocol_success(
                id,
                json!({
                    "running": true,
                    "pid": std::process::id(),
                    "protocol": PROTOCOL_VERSION,
                }),
            );
            write_frame(&mut stream, &body)?;
        }
        "shutdown" => {
            shutdown.store(true, Ordering::SeqCst);
            write_frame(
                &mut stream,
                &protocol_success(id, json!({ "stopping": true })),
            )?;
        }
        "runtimes.list" => {
            let list = runtimes.list();
            write_frame(
                &mut stream,
                &protocol_success(id, json!({ "runtimes": list })),
            )?;
        }
        "runtimes.install" => match handle_runtimes_install(runtimes, &request, log) {
            Ok(status) => {
                write_frame(&mut stream, &protocol_success(id, json!(status)))?;
            }
            Err((message, cause, action)) => {
                reply_error(&mut stream, id, -32010, &message, &cause, &action)?;
            }
        },
        "runtimes.job" => match handle_runtimes_job(runtimes, &request) {
            Ok(status) => {
                write_frame(&mut stream, &protocol_success(id, json!(status)))?;
            }
            Err((message, cause, action)) => {
                reply_error(&mut stream, id, -32011, &message, &cause, &action)?;
            }
        },
        "runtimes.verify" => match handle_runtimes_verify(runtimes, &request, log) {
            Ok(rows) => {
                write_frame(
                    &mut stream,
                    &protocol_success(id, json!({ "results": rows })),
                )?;
            }
            Err((message, cause, action)) => {
                reply_error(&mut stream, id, -32012, &message, &cause, &action)?;
            }
        },
        "ports.check" => match handle_ports_check(&request, log) {
            Ok(rows) => {
                write_frame(
                    &mut stream,
                    &protocol_success(id, json!({ "results": rows })),
                )?;
            }
            Err((message, cause, action)) => {
                reply_error(&mut stream, id, -32020, &message, &cause, &action)?;
            }
        },
        "db.start" => match handle_db_start(db, &request, log) {
            Ok(status) => {
                write_frame(&mut stream, &protocol_success(id, json!(status)))?;
            }
            Err((message, cause, action)) => {
                reply_error(&mut stream, id, -32030, &message, &cause, &action)?;
            }
        },
        "db.stop" => match handle_db_stop(db, &request, log) {
            Ok(status) => {
                write_frame(&mut stream, &protocol_success(id, json!(status)))?;
            }
            Err((message, cause, action)) => {
                reply_error(&mut stream, id, -32031, &message, &cause, &action)?;
            }
        },
        "db.backups" => match handle_db_backups(db, log) {
            Ok(rows) => {
                write_frame(
                    &mut stream,
                    &protocol_success(id, json!({ "backups": rows })),
                )?;
            }
            Err((message, cause, action)) => {
                reply_error(&mut stream, id, -32037, &message, &cause, &action)?;
            }
        },
        "db.status" => {
            let status = db.status();
            write_frame(&mut stream, &protocol_success(id, json!(status)))?;
        }
        "db.job" => match handle_db_job(db, &request) {
            Ok(status) => {
                write_frame(&mut stream, &protocol_success(id, json!(status)))?;
            }
            Err((message, cause, action)) => {
                reply_error(&mut stream, id, -32032, &message, &cause, &action)?;
            }
        },
        "db.kill" => match handle_db_kill(db, &request, log) {
            Ok(()) => {
                write_frame(
                    &mut stream,
                    &protocol_success(id, json!({ "killed": true })),
                )?;
            }
            Err((message, cause, action)) => {
                reply_error(&mut stream, id, -32033, &message, &cause, &action)?;
            }
        },
        "db.quarantine" => match handle_db_quarantine(db, log) {
            Ok(manifest) => {
                write_frame(&mut stream, &protocol_success(id, json!(manifest)))?;
            }
            Err((message, cause, action)) => {
                reply_error(&mut stream, id, -32034, &message, &cause, &action)?;
            }
        },
        "db.quarantine.list" => match db.quarantine_list() {
            Ok(timestamps) => {
                write_frame(
                    &mut stream,
                    &protocol_success(id, json!({ "timestamps": timestamps })),
                )?;
            }
            Err(error) => {
                reply_error(
                    &mut stream,
                    id,
                    -32035,
                    &error.message,
                    &error.cause,
                    &error.action,
                )?;
            }
        },
        "db.quarantine.restore" => match handle_db_quarantine_restore(db, &request, log) {
            Ok(manifest) => {
                write_frame(&mut stream, &protocol_success(id, json!(manifest)))?;
            }
            Err((message, cause, action)) => {
                reply_error(&mut stream, id, -32036, &message, &cause, &action)?;
            }
        },
        "stack.start" => match handle_stack_start(stack, &request, log) {
            Ok(status) => {
                write_frame(&mut stream, &protocol_success(id, json!(status)))?;
            }
            Err((message, cause, action)) => {
                reply_error(&mut stream, id, -32040, &message, &cause, &action)?;
            }
        },
        "stack.stop" => match handle_stack_stop(stack, &request, log) {
            Ok(status) => {
                write_frame(&mut stream, &protocol_success(id, json!(status)))?;
            }
            Err((message, cause, action)) => {
                reply_error(&mut stream, id, -32041, &message, &cause, &action)?;
            }
        },
        "tls.ca" => match stack.ca_info() {
            Ok(info) => {
                write_frame(&mut stream, &protocol_success(id, json!(info)))?;
            }
            Err(error) => {
                log.error("tls", &error.message, &error.cause, &error.action);
                reply_error(
                    &mut stream,
                    id,
                    -32051,
                    &error.message,
                    &error.cause,
                    &error.action,
                )?;
            }
        },
        "projects.list" => {
            let report = stack.projects();
            write_frame(&mut stream, &protocol_success(id, json!(report)))?;
        }
        "projects.create" => match handle_projects_create(stack, &request, log) {
            Ok(created) => {
                write_frame(&mut stream, &protocol_success(id, json!(created)))?;
            }
            Err((message, cause, action)) => {
                reply_error(&mut stream, id, -32050, &message, &cause, &action)?;
            }
        },
        "stack.status" => {
            let status = stack.status();
            write_frame(&mut stream, &protocol_success(id, json!(status)))?;
        }
        "stack.job" => match handle_stack_job(stack, &request) {
            Ok(status) => {
                write_frame(&mut stream, &protocol_success(id, json!(status)))?;
            }
            Err((message, cause, action)) => {
                reply_error(&mut stream, id, -32042, &message, &cause, &action)?;
            }
        },
        other => {
            reply_error(
                &mut stream,
                id,
                -32601,
                "método desconocido",
                &format!("el método {other} no existe"),
                "usa status, shutdown, runtimes.*, ports.check, db.*, stack.*, projects.* o tls.ca",
            )?;
        }
    }
    wait_for_close_timed(&mut stream, log)
}

fn handle_ports_check(
    request: &Value,
    log: &Logger,
) -> Result<Vec<serde_json::Value>, (String, String, String)> {
    let expected_pid = request
        .pointer("/params/expected_pid")
        .and_then(Value::as_u64)
        .map(|v| v as u32);
    let mut ports: Vec<u16> = Vec::new();
    if let Some(list) = request.pointer("/params/ports").and_then(Value::as_array) {
        for item in list {
            let Some(port) = item.as_u64() else {
                return Err((
                    "parámetros inválidos".into(),
                    "ports debe ser una lista de números".into(),
                    "pasa ports: [8080, 3306]".into(),
                ));
            };
            if port > u16::MAX as u64 {
                return Err((
                    "puerto fuera de rango".into(),
                    format!("{port} no cabe en u16"),
                    "usa un puerto entre 1 y 65535".into(),
                ));
            }
            ports.push(port as u16);
        }
    } else if let Some(port) = request.pointer("/params/port").and_then(Value::as_u64) {
        if port > u16::MAX as u64 {
            return Err((
                "puerto fuera de rango".into(),
                format!("{port} no cabe en u16"),
                "usa un puerto entre 1 y 65535".into(),
            ));
        }
        ports.push(port as u16);
    }
    if ports.is_empty() {
        return Err((
            "parámetros incompletos".into(),
            "falta port o ports".into(),
            "pasa port: 8080 o ports: [8080, 3306]".into(),
        ));
    }

    let mut rows = Vec::new();
    for (port, result) in ports
        .iter()
        .copied()
        .zip(hostig_ports::check_many(&ports, expected_pid))
    {
        match result {
            Ok(row) => {
                rows.push(serde_json::to_value(row).unwrap_or(json!({})));
            }
            Err(error) => {
                log.error("ports", &error.message, &error.cause, &error.action);
                rows.push(json!({
                    "port": port,
                    "status": "error",
                    "conflict": true,
                    "cause": error.cause,
                    "action": error.action,
                    "message": error.message,
                }));
            }
        }
    }
    Ok(rows)
}

fn handle_runtimes_install(
    runtimes: &RuntimeService,
    request: &Value,
    log: &Logger,
) -> Result<hostig_runtimes::JobStatus, (String, String, String)> {
    let component = request
        .pointer("/params/component")
        .and_then(Value::as_str)
        .unwrap_or("");
    let version = request
        .pointer("/params/version")
        .and_then(Value::as_str)
        .unwrap_or("");
    if component.is_empty() || version.is_empty() {
        return Err((
            "parámetros incompletos".into(),
            "faltan component o version".into(),
            "usa component@version, por ejemplo php@8.4.29".into(),
        ));
    }
    match runtimes.start_install(component, version) {
        Ok(status) => Ok(status),
        Err(error) => {
            log.error("runtimes", &error.message, &error.cause, &error.action);
            Err((error.message, error.cause, error.action))
        }
    }
}

fn handle_runtimes_job(
    runtimes: &RuntimeService,
    request: &Value,
) -> Result<hostig_runtimes::JobStatus, (String, String, String)> {
    let job_id = request
        .pointer("/params/job_id")
        .and_then(Value::as_str)
        .unwrap_or("");
    if job_id.is_empty() {
        return Err((
            "parámetros incompletos".into(),
            "falta job_id".into(),
            "usa el id que devolvió runtimes.install".into(),
        ));
    }
    runtimes
        .job(job_id)
        .map_err(|error| (error.message, error.cause, error.action))
}

fn handle_db_start(
    db: &Arc<DbService>,
    request: &Value,
    log: &Logger,
) -> Result<hostig_processes::mariadb::DbJobStatus, (String, String, String)> {
    let mut start = StartRequest::default();
    if let Some(id) = request.pointer("/params/id").and_then(Value::as_str) {
        if !id.is_empty() {
            start.id = id.to_string();
        }
    }
    if let Some(version) = request.pointer("/params/version").and_then(Value::as_str) {
        if !version.is_empty() {
            start.version = version.to_string();
        }
    } else {
        start.version = DEFAULT_MARIADB_VERSION.to_string();
    }
    if let Some(port) = request.pointer("/params/port").and_then(Value::as_u64) {
        if port > 0 && port <= u64::from(u16::MAX) {
            start.port = port as u16;
        }
    }
    match db.start_async(start) {
        Ok(status) => Ok(status),
        Err(error) => {
            log.error("processes", &error.message, &error.cause, &error.action);
            Err((error.message, error.cause, error.action))
        }
    }
}

fn parse_stop_options(request: &Value) -> Result<StopOptions, (String, String, String)> {
    let without_backup = request
        .pointer("/params/without_backup")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let system_shutdown = request
        .pointer("/params/system_shutdown")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if without_backup {
        let confirm = request
            .pointer("/params/confirm")
            .and_then(Value::as_str)
            .unwrap_or("");
        if confirm != WITHOUT_BACKUP_CONFIRM {
            return Err((
                "confirmación de cierre sin copia inválida".into(),
                format!("se esperaba escribir {WITHOUT_BACKUP_CONFIRM}"),
                format!("hostig stop --without-backup y escribe {WITHOUT_BACKUP_CONFIRM}"),
            ));
        }
    }
    Ok(StopOptions {
        without_backup,
        system_shutdown,
    })
}

fn handle_db_stop(
    db: &Arc<DbService>,
    request: &Value,
    log: &Logger,
) -> Result<hostig_processes::mariadb::DbJobStatus, (String, String, String)> {
    let options = parse_stop_options(request)?;
    if options.without_backup {
        log.info(
            "backup",
            "cierre sin copia (stop --without-backup confirmado)",
        );
    }
    match db.stop_async_with(options) {
        Ok(status) => Ok(status),
        Err(error) => {
            log.error("processes", &error.message, &error.cause, &error.action);
            Err((error.message, error.cause, error.action))
        }
    }
}

fn handle_db_backups(db: &DbService, log: &Logger) -> Result<Vec<Value>, (String, String, String)> {
    match db.list_backups() {
        Ok(entries) => Ok(entries
            .into_iter()
            .map(|e| {
                json!({
                    "schema": e.schema,
                    "path": e.path.display().to_string(),
                    "created_unix": e.created_unix,
                    "size_bytes": e.size_bytes,
                })
            })
            .collect()),
        Err(error) => {
            log.error("backup", &error.message, &error.cause, &error.action);
            Err((error.message, error.cause, error.action))
        }
    }
}

fn handle_db_job(
    db: &DbService,
    request: &Value,
) -> Result<hostig_processes::mariadb::DbJobStatus, (String, String, String)> {
    let job_id = request
        .pointer("/params/job_id")
        .and_then(Value::as_str)
        .unwrap_or("");
    if job_id.is_empty() {
        return Err((
            "parámetros incompletos".into(),
            "falta job_id".into(),
            "usa el id que devolvió db.start o db.stop".into(),
        ));
    }
    db.job(job_id)
        .map_err(|error| (error.message, error.cause, error.action))
}

fn handle_db_quarantine(
    db: &DbService,
    log: &Logger,
) -> Result<hostig_processes::mariadb::QuarantineManifest, (String, String, String)> {
    match db.quarantine() {
        Ok(manifest) => {
            log.info("processes", &format!("cuarentena {}", manifest.timestamp));
            Ok(manifest)
        }
        Err(error) => {
            log.error("processes", &error.message, &error.cause, &error.action);
            Err((error.message, error.cause, error.action))
        }
    }
}

fn handle_db_quarantine_restore(
    db: &DbService,
    request: &Value,
    log: &Logger,
) -> Result<hostig_processes::mariadb::QuarantineManifest, (String, String, String)> {
    let timestamp = request
        .pointer("/params/timestamp")
        .and_then(Value::as_str)
        .unwrap_or("");
    if timestamp.is_empty() {
        return Err((
            "parámetros incompletos".into(),
            "falta timestamp".into(),
            "usa hostig db quarantine restore <timestamp>".into(),
        ));
    }
    match db.quarantine_restore(timestamp) {
        Ok(manifest) => {
            log.info("processes", &format!("restaurada cuarentena {timestamp}"));
            Ok(manifest)
        }
        Err(error) => {
            log.error("processes", &error.message, &error.cause, &error.action);
            Err((error.message, error.cause, error.action))
        }
    }
}

fn handle_db_kill(
    db: &DbService,
    request: &Value,
    log: &Logger,
) -> Result<(), (String, String, String)> {
    let pid = request
        .pointer("/params/pid")
        .and_then(Value::as_u64)
        .ok_or_else(|| {
            (
                "parámetros incompletos".into(),
                "falta pid".into(),
                "usa hostig db kill <pid>".into(),
            )
        })?;
    if pid == 0 || pid > u64::from(u32::MAX) {
        return Err((
            "PID inválido".into(),
            format!("pid={pid}"),
            "cita el PID de hostig db status".into(),
        ));
    }
    match db.kill(pid as u32) {
        Ok(()) => {
            log.info("processes", &format!("kill de emergencia del pid {pid}"));
            Ok(())
        }
        Err(error) => {
            log.error("processes", &error.message, &error.cause, &error.action);
            Err((error.message, error.cause, error.action))
        }
    }
}

fn handle_projects_create(
    stack: &Arc<StackService>,
    request: &Value,
    log: &Logger,
) -> Result<hostig_processes::ProjectCreated, (String, String, String)> {
    let name = request
        .pointer("/params/name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let with_db = request
        .pointer("/params/with_db")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    stack.create_project(&name, with_db).map_err(|error| {
        log.error("projects", &error.message, &error.cause, &error.action);
        (error.message, error.cause, error.action)
    })
}

fn handle_stack_start(
    stack: &Arc<StackService>,
    request: &Value,
    log: &Logger,
) -> Result<hostig_processes::StackJobStatus, (String, String, String)> {
    let mut start = StackStartRequest::default();
    if let Some(port) = request.pointer("/params/http_port").and_then(Value::as_u64) {
        if port > u16::MAX as u64 {
            return Err((
                "puerto HTTP fuera de rango".into(),
                format!("{port}"),
                "usa 8080-8099".into(),
            ));
        }
        start.http_port = Some(port as u16);
    }
    if let Some(port) = request.pointer("/params/db_port").and_then(Value::as_u64) {
        if port > u16::MAX as u64 {
            return Err((
                "puerto MariaDB fuera de rango".into(),
                format!("{port}"),
                "usa 3306-3399".into(),
            ));
        }
        start.db_port = Some(port as u16);
    }
    if let Some(v) = request
        .pointer("/params/db_version")
        .and_then(Value::as_str)
    {
        start.db_version = Some(v.to_string());
    }
    if let Some(n) = request
        .pointer("/params/php_pool_size")
        .and_then(Value::as_u64)
    {
        start.php_pool_size = Some(n as u32);
    }
    if let Some(n) = request
        .pointer("/params/php_fcgi_max_requests")
        .and_then(Value::as_u64)
    {
        start.php_fcgi_max_requests = Some(n as u32);
    }
    match stack.start_async(start) {
        Ok(status) => {
            log.info("processes", &format!("stack.start job {}", status.job_id));
            Ok(status)
        }
        Err(error) => {
            log.error("processes", &error.message, &error.cause, &error.action);
            Err((error.message, error.cause, error.action))
        }
    }
}

fn handle_stack_stop(
    stack: &Arc<StackService>,
    request: &Value,
    log: &Logger,
) -> Result<hostig_processes::StackJobStatus, (String, String, String)> {
    let options = parse_stop_options(request)?;
    if options.without_backup {
        log.info(
            "backup",
            "cierre sin copia (stop --without-backup confirmado)",
        );
    }
    match stack.stop_async_with(options) {
        Ok(status) => {
            log.info("processes", &format!("stack.stop job {}", status.job_id));
            Ok(status)
        }
        Err(error) => {
            log.error("processes", &error.message, &error.cause, &error.action);
            Err((error.message, error.cause, error.action))
        }
    }
}

fn handle_stack_job(
    stack: &StackService,
    request: &Value,
) -> Result<hostig_processes::StackJobStatus, (String, String, String)> {
    let job_id = request
        .pointer("/params/job_id")
        .and_then(Value::as_str)
        .unwrap_or("");
    if job_id.is_empty() {
        return Err((
            "parámetros incompletos".into(),
            "falta job_id".into(),
            "usa el id que devolvió stack.start o stack.stop".into(),
        ));
    }
    stack
        .job(job_id)
        .map_err(|error| (error.message, error.cause, error.action))
}

fn handle_runtimes_verify(
    runtimes: &RuntimeService,
    request: &Value,
    log: &Logger,
) -> Result<Vec<hostig_runtimes::VerifyRow>, (String, String, String)> {
    let component = request.pointer("/params/component").and_then(Value::as_str);
    let version = request.pointer("/params/version").and_then(Value::as_str);
    match runtimes.verify(component, version) {
        Ok(rows) => {
            for row in &rows {
                if !row.ok {
                    log.error(
                        "runtimes",
                        "verificación fallida",
                        &row.detail,
                        "reinstala el runtime afectado",
                    );
                }
            }
            Ok(rows)
        }
        Err(error) => {
            log.error("runtimes", &error.message, &error.cause, &error.action);
            Err((error.message, error.cause, error.action))
        }
    }
}

fn read_frame_timed(
    stream: &mut Box<dyn ByteStream>,
    log: &Logger,
    cause: &str,
) -> Result<Vec<u8>, FrameError> {
    match with_idle_timeout(stream, |s| read_frame(s)) {
        IdleOutcome::Done(result) => result,
        IdleOutcome::TimedOut => {
            log.error(
                "ipc",
                "conexión cerrada por inactividad",
                cause,
                "envía el mensaje o cierra la conexión; el supervisor sigue atendiendo",
            );
            Err(FrameError::Io(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                cause,
            )))
        }
        IdleOutcome::CloneFailed(error) => {
            log.error(
                "ipc",
                "conexión cerrada",
                &format!("no se pudo clonar el descriptor para aplicar el timeout: {error}"),
                "libera descriptores o reduce la carga; el supervisor sigue atendiendo",
            );
            let _ = stream.interrupt();
            Err(FrameError::Io(error))
        }
    }
}

fn wait_for_close_timed(stream: &mut Box<dyn ByteStream>, log: &Logger) -> std::io::Result<()> {
    match with_idle_timeout(stream, |s| wait_for_close(s)) {
        IdleOutcome::Done(result) => result,
        IdleOutcome::TimedOut => {
            log.error(
                "ipc",
                "conexión cerrada por inactividad",
                "el cliente no cerró la conexión a tiempo",
                "cierra el cliente tras leer la respuesta; el supervisor sigue atendiendo",
            );
            let _ = stream.interrupt();
            Ok(())
        }
        IdleOutcome::CloneFailed(error) => {
            log.error(
                "ipc",
                "conexión cerrada",
                &format!("no se pudo clonar el descriptor para aplicar el timeout: {error}"),
                "libera descriptores o reduce la carga; el supervisor sigue atendiendo",
            );
            let _ = stream.interrupt();
            Err(error)
        }
    }
}

enum IdleOutcome<T> {
    Done(T),
    TimedOut,
    CloneFailed(std::io::Error),
}

fn with_idle_timeout<T>(
    stream: &mut Box<dyn ByteStream>,
    op: impl FnOnce(&mut dyn ByteStream) -> T,
) -> IdleOutcome<T> {
    let abort = match stream.try_clone() {
        Ok(clone) => Arc::new(std::sync::Mutex::new(Some(clone))),
        Err(error) => return IdleOutcome::CloneFailed(error),
    };
    let timed_out = Arc::new(AtomicBool::new(false));
    let abort_t = Arc::clone(&abort);
    let timed_out_t = Arc::clone(&timed_out);
    let (cancel_tx, cancel_rx) = std::sync::mpsc::channel::<()>();
    let timer = std::thread::spawn(move || {
        if cancel_rx.recv_timeout(SESSION_IDLE).is_ok() {
            return;
        }
        if let Ok(mut guard) = abort_t.lock() {
            if let Some(mut clone) = guard.take() {
                let _ = clone.interrupt();
                timed_out_t.store(true, Ordering::SeqCst);
                // Drop cierra el handle duplicado sin DisconnectNamedPipe en Windows.
                drop(clone);
            }
        }
    });
    let result = op(stream.as_mut());
    let _ = cancel_tx.send(());
    if let Ok(mut guard) = abort.lock() {
        // Cierra la copia: CloseHandle / close(2), sin olvidar el descriptor.
        drop(guard.take());
    }
    let _ = timer.join();
    if timed_out.load(Ordering::SeqCst) {
        IdleOutcome::TimedOut
    } else {
        IdleOutcome::Done(result)
    }
}

fn wait_for_close<R: Read + ?Sized>(stream: &mut R) -> std::io::Result<()> {
    let mut buf = [0u8; 1];
    match stream.read(&mut buf) {
        Ok(0) => Ok(()),
        Ok(_) => Ok(()),
        Err(error) if closed(&error) || is_timeout(&error) => Ok(()),
        Err(error) => Err(error),
    }
}

fn closed(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::UnexpectedEof
        || error.kind() == std::io::ErrorKind::ConnectionReset
        || error.kind() == std::io::ErrorKind::BrokenPipe
}

fn is_timeout(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::TimedOut || error.kind() == std::io::ErrorKind::WouldBlock
}

fn reject_large<W: std::io::Write + ?Sized>(
    stream: &mut W,
    log: &Logger,
    id: Option<u64>,
    len: u32,
) {
    let cause = format!("el mensaje declara {len} bytes y el máximo es {MAX_FRAME_LEN}");
    let action = "cierra esa conexión; el supervisor sigue en marcha";
    log.error("ipc", "mensaje rechazado", &cause, action);
    let _ = write_frame(
        stream,
        &error_response(id, -32002, "mensaje demasiado grande", &cause, action),
    );
}

fn parse(raw: &[u8]) -> std::io::Result<Value> {
    serde_json::from_slice(raw)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error.to_string()))
}

fn request_id(value: &Value) -> Option<u64> {
    value.get("id").and_then(Value::as_u64)
}

fn request_method(value: &Value) -> &str {
    value.get("method").and_then(Value::as_str).unwrap_or("")
}

fn reply_error<W: std::io::Write + ?Sized>(
    stream: &mut W,
    id: Option<u64>,
    code: i64,
    message: &str,
    cause: &str,
    action: &str,
) -> std::io::Result<()> {
    write_frame(stream, &error_response(id, code, message, cause, action))?;
    Ok(())
}
