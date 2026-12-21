//! Integración PHP + Apache (bloque 4 + revisión). En Linux/macOS se saltan hasta la fase 1b.
//!
//! Requiere `HOSTIG_ALLOW_JOB_WITHOUT_BREAKAWAY=1` en CI/IDE (ADR 0011).

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use hostig_ports::{check as check_port, PortState};
use hostig_processes::apache::{self, ApacheSettings, ApacheState};
use hostig_processes::mariadb::{DbService, DbState, DEFAULT_MARIADB_VERSION};
use hostig_processes::php::{PhpSettings, PhpState, DEFAULT_PHP_VERSION};
use hostig_processes::{StackService, StackStartRequest, ALLOW_JOB_WITHOUT_BREAKAWAY_ENV};
use hostig_runtimes::{runtime_dir, Catalog, RuntimeService, MANIFEST_NAME};

/// Windows (fase 1) y Linux x64 (fase 1b). macOS espera a la fase 1c.
fn skip_unless_windows() -> bool {
    if cfg!(windows) || cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        return false;
    }
    eprintln!("omitido: integración PHP/Apache en macOS llega con la fase 1c");
    true
}

fn allow_job_for_tests() {
    std::env::set_var(ALLOW_JOB_WITHOUT_BREAKAWAY_ENV, "1");
}

fn data_dir() -> tempfile::TempDir {
    if let Ok(cache) = std::env::var("HOSTIG_STACK_IT_CACHE") {
        let path = PathBuf::from(cache);
        std::fs::create_dir_all(&path).expect("cache dir");
        let tmp = tempfile::tempdir().expect("tmp");
        let cached = path.join("runtimes");
        if cached.is_dir() {
            copy_dir_recursive(&cached, &tmp.path().join("runtimes")).expect("copiar cache");
        }
        return tmp;
    }
    if let Ok(cache) = std::env::var("HOSTIG_MARIADB_IT_CACHE") {
        let path = PathBuf::from(cache);
        let tmp = tempfile::tempdir().expect("tmp");
        let cached = path.join("runtimes");
        if cached.is_dir() {
            let _ = copy_dir_recursive(&cached, &tmp.path().join("runtimes"));
        }
        return tmp;
    }
    tempfile::tempdir().expect("tmp")
}

fn persist_runtime_cache(tmp: &Path) {
    let cache = std::env::var("HOSTIG_STACK_IT_CACHE")
        .or_else(|_| std::env::var("HOSTIG_MARIADB_IT_CACHE"));
    let Ok(cache) = cache else {
        return;
    };
    let src = tmp.join("runtimes");
    if !src.is_dir() {
        return;
    }
    let dest = PathBuf::from(cache).join("runtimes");
    let _ = std::fs::create_dir_all(&dest);
    let _ = copy_dir_recursive(&src, &dest);
}

fn copy_dir_recursive(src: &Path, dest: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dest)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let to = dest.join(entry.file_name());
        // Los runtimes de Linux traen enlaces simbólicos relativos: se copian como enlaces.
        #[cfg(unix)]
        if entry.file_type()?.is_symlink() {
            if std::fs::symlink_metadata(&to).is_err() {
                std::os::unix::fs::symlink(std::fs::read_link(&from)?, &to)?;
            }
            continue;
        }
        if from.is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else if !to.is_file() {
            std::fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

fn test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    // Si un test panica con el lock, no envenenar al resto.
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn ensure_runtime(data: &Path, component: &str, version: &str) {
    let catalog = Catalog::embedded().expect("catálogo");
    let entry = catalog
        .find(component, version)
        .expect("en catálogo")
        .clone();
    let root = runtime_dir(data, &entry);
    if hostig_runtimes::installed_matches(data, &entry) {
        return;
    }
    // Build anterior de la misma versión: lo sustituye la instalación.
    if root.join(MANIFEST_NAME).is_file() {
        RuntimeService::with_embedded(data)
            .expect("runtimes")
            .install_blocking(component, version)
            .expect("sustituir el build anterior");
        return;
    }
    // Destino a medias (carrera de tests en paralelo o caché rota).
    if root.exists() {
        let _ = std::fs::remove_dir_all(&root);
    }
    let service = RuntimeService::with_embedded(data).expect("runtimes");
    let mut last = None;
    for attempt in 1..=3u32 {
        match service.install_blocking(component, version) {
            Ok(_) => return,
            Err(error) => {
                if root.exists() {
                    let _ = std::fs::remove_dir_all(&root);
                }
                last = Some(error.to_string());
                if attempt < 3 {
                    thread::sleep(Duration::from_millis(500 * u64::from(attempt)));
                }
            }
        }
    }
    panic!(
        "instalar {component}@{version} tras reintentos: {}",
        last.unwrap_or_default()
    );
}

fn ensure_stack_runtimes(data: &Path) {
    ensure_runtime(data, "mariadb", DEFAULT_MARIADB_VERSION);
    ensure_runtime(data, "php", DEFAULT_PHP_VERSION);
    ensure_runtime(data, "apache", apache::DEFAULT_APACHE_VERSION);
}

fn free_port() -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
    listener.local_addr().expect("addr").port()
}

fn wait_stack_job(stack: &StackService, job_id: &str, budget: Duration) {
    let deadline = Instant::now() + budget;
    loop {
        let job = stack.job(job_id).expect("job");
        match job.state.as_str() {
            "succeeded" => return,
            "failed" => {
                let err = job.error.expect("error");
                panic!("{}: {} ({})", err.message, err.cause, err.action);
            }
            _ if Instant::now() > deadline => panic!("job {job_id} no terminó a tiempo"),
            _ => thread::sleep(Duration::from_millis(250)),
        }
    }
}

fn http_get(port: u16, path: &str) -> (u16, String) {
    let addr = format!("127.0.0.1:{port}");
    let mut stream = TcpStream::connect(&addr).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let req = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    stream.write_all(req.as_bytes()).unwrap();
    let mut buf = Vec::new();
    let _ = stream.read_to_end(&mut buf);
    let text = String::from_utf8_lossy(&buf).into_owned();
    let code = text
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    (code, text)
}

/// GET con otro `Host` (proyectos en `<nombre>.localhost`). Reintenta hasta
/// `budget` mientras no llegue un 200 que contenga `expect`: hasta que Apache se
/// reinicia con el proyecto, ese Host lo atiende el sitio por defecto.
fn http_body_host_eventually(
    port: u16,
    host: &str,
    path: &str,
    expect: &str,
    budget: Duration,
) -> (u16, String) {
    let deadline = Instant::now() + budget;
    loop {
        let result = (|| -> std::io::Result<(u16, String)> {
            let mut stream = TcpStream::connect(("127.0.0.1", port))?;
            stream.set_read_timeout(Some(Duration::from_secs(5)))?;
            let req =
                format!("GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\n\r\n");
            stream.write_all(req.as_bytes())?;
            let mut buf = Vec::new();
            let _ = stream.read_to_end(&mut buf);
            let text = String::from_utf8_lossy(&buf).into_owned();
            let code = text
                .lines()
                .next()
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|c| c.parse().ok())
                .unwrap_or(0);
            let body = text
                .split_once("\r\n\r\n")
                .map(|(_, b)| b.to_string())
                .unwrap_or_default();
            Ok((code, body))
        })();
        match result {
            Ok((200, body)) if body.contains(expect) => return (200, body),
            Ok(other) if Instant::now() >= deadline => return other,
            Err(error) if Instant::now() >= deadline => return (0, error.to_string()),
            _ => thread::sleep(Duration::from_millis(250)),
        }
    }
}

/// GET por HTTPS validando la cadena contra la CA de Hostig y el nombre `host`
/// (como haría un navegador que confía en la CA).
fn https_body(
    port: u16,
    ca_pem: &Path,
    host: &str,
    path: &str,
) -> std::result::Result<String, String> {
    use std::sync::Arc as StdArc;
    let mut roots = rustls::RootCertStore::empty();
    let pem = std::fs::read(ca_pem).map_err(|e| e.to_string())?;
    for cert in rustls_pemfile::certs(&mut pem.as_slice()) {
        roots
            .add(cert.map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    }
    // ring basta para el test (sin poscuántica); aws-lc pediría cmake/nasm en CI.
    #[allow(deprecated)]
    let provider = StdArc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let name =
        rustls::pki_types::ServerName::try_from(host.to_string()).map_err(|e| e.to_string())?;
    let mut conn =
        rustls::ClientConnection::new(StdArc::new(config), name).map_err(|e| e.to_string())?;
    let mut sock = TcpStream::connect(("127.0.0.1", port)).map_err(|e| e.to_string())?;
    sock.set_read_timeout(Some(Duration::from_secs(5))).ok();
    let mut tls = rustls::Stream::new(&mut conn, &mut sock);
    let req = format!("GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\n\r\n");
    tls.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    match tls.read_to_end(&mut buf) {
        Ok(_) => {}
        // Apache cierra sin close_notify a veces: lo leído vale.
        Err(e) if !buf.is_empty() || e.kind() == std::io::ErrorKind::UnexpectedEof => {}
        Err(e) => return Err(e.to_string()),
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

fn http_body(port: u16, path: &str) -> (u16, String) {
    let (code, raw) = http_get(port, path);
    let body = raw
        .split_once("\r\n\r\n")
        .map(|(_, b)| b.to_string())
        .unwrap_or_default();
    (code, body)
}

fn make_stack(data: &Path) -> Arc<StackService> {
    let db = Arc::new(DbService::with_embedded(data).expect("db"));
    let php = Arc::new(hostig_processes::php::PhpService::with_embedded(data).expect("php"));
    let apache =
        Arc::new(hostig_processes::apache::ApacheService::with_embedded(data).expect("apache"));
    php.set_settings_for_tests(PhpSettings {
        pool_size: 2,
        start_total_secs: 60,
        health_interval_secs: 1,
        ..PhpSettings::default()
    })
    .unwrap();
    apache
        .set_settings_for_tests(ApacheSettings {
            // Cada test con su HTTPS: en paralelo todos querrían el 8443.
            https_port: free_port(),
            start_total_secs: 60,
            health_interval_secs: 1,
            ..ApacheSettings::default()
        })
        .unwrap();
    Arc::new(StackService::new(data, db, php, apache))
}

fn start_stack(stack: &Arc<StackService>, http_port: u16, db_port: u16) -> u16 {
    let job = stack
        .start_async(StackStartRequest {
            http_port: Some(http_port),
            db_port: Some(db_port),
            php_pool_size: Some(2),
            ..StackStartRequest::default()
        })
        .expect("start");
    wait_stack_job(stack, &job.job_id, Duration::from_secs(300));
    stack.apache.status().port
}

fn stop_stack(stack: &Arc<StackService>) {
    let stop = stack.stop_async().expect("stop");
    wait_stack_job(stack, &stop.job_id, Duration::from_secs(120));
}

#[test]
fn ciclo_completo_start_health_stop() {
    if skip_unless_windows() {
        return;
    }
    let _guard = test_lock();
    allow_job_for_tests();
    let tmp = data_dir();
    ensure_stack_runtimes(tmp.path());
    persist_runtime_cache(tmp.path());

    let http_port = hostig_ports::suggest(8080, hostig_ports::ranges::HTTP.clone()).unwrap_or(8080);
    let db_port = free_port();
    let stack = make_stack(tmp.path());
    let job = stack
        .start_async(StackStartRequest {
            http_port: Some(http_port),
            db_port: Some(db_port),
            php_pool_size: Some(2),
            ..StackStartRequest::default()
        })
        .expect("start");
    wait_stack_job(&stack, &job.job_id, Duration::from_secs(300));

    let status = stack.status();
    let http = status.apache.get("port").and_then(|v| v.as_u64()).unwrap() as u16;
    let (code, body) = http_get(http, "/__hostig/health");
    assert_eq!(code, 200, "health body={body}");

    let db_pid = status
        .mariadb
        .get("pid")
        .and_then(|v| v.as_u64())
        .map(|p| p as u32);
    let apache_pid = status
        .apache
        .get("pid")
        .and_then(|v| v.as_u64())
        .map(|p| p as u32);
    let children = apache_pid.map(apache::child_pids).unwrap_or_default();

    let stop = stack.stop_async().expect("stop");
    wait_stack_job(&stack, &stop.job_id, Duration::from_secs(120));

    assert_eq!(stack.db.status().state, DbState::Stopped);
    assert_eq!(stack.php.status().state, PhpState::Stopped);
    assert_eq!(stack.apache.status().state, ApacheState::Stopped);
    if let Some(pid) = db_pid {
        assert!(!hostig_ipc::process_is_running(pid));
    }
    if let Some(pid) = apache_pid {
        assert!(
            !hostig_ipc::process_is_running(pid),
            "el padre httpd debe haber salido"
        );
    }
    // Tras SetEvent/TerminateProcess el worker puede tardar un instante en salir.
    let deadline = Instant::now() + Duration::from_secs(5);
    for child in &children {
        while hostig_ipc::process_is_running(*child) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(100));
        }
        assert!(
            !hostig_ipc::process_is_running(*child),
            "no debe quedar httpd hijo {child}"
        );
    }
    assert!(matches!(check_port(http, None), Ok(PortState::Libre)));
    assert!(matches!(check_port(db_port, None), Ok(PortState::Libre)));
}

#[test]
fn reciclado_fcgi_max_requests_no_cuenta_backoff() {
    if skip_unless_windows() {
        return;
    }
    let _guard = test_lock();
    allow_job_for_tests();
    let tmp = data_dir();
    ensure_stack_runtimes(tmp.path());
    persist_runtime_cache(tmp.path());

    let http_port = hostig_ports::suggest(8081, hostig_ports::ranges::HTTP.clone()).unwrap();
    let db_port = free_port();
    let stack = make_stack(tmp.path());
    stack
        .php
        .set_settings_for_tests(PhpSettings {
            pool_size: 2,
            fcgi_max_requests: 20,
            health_interval_secs: 1,
            ..PhpSettings::default()
        })
        .unwrap();

    let job = stack
        .start_async(StackStartRequest {
            http_port: Some(http_port),
            db_port: Some(db_port),
            php_pool_size: Some(2),
            php_fcgi_max_requests: Some(20),
            ..StackStartRequest::default()
        })
        .expect("start");
    wait_stack_job(&stack, &job.job_id, Duration::from_secs(300));
    let http = stack.apache.status().port;

    for i in 0..200 {
        let (code, body) = http_get(http, "/");
        assert_eq!(code, 200, "petición {i}: {body}");
    }
    assert_eq!(
        stack.php.crash_restart_count(),
        0,
        "el reciclado no debe contar para el backoff"
    );

    stop_stack(&stack);
}

#[test]
fn muerte_php_cgi_reinicia_y_apache_sigue() {
    if skip_unless_windows() {
        return;
    }
    let _guard = test_lock();
    allow_job_for_tests();
    let tmp = data_dir();
    ensure_stack_runtimes(tmp.path());
    persist_runtime_cache(tmp.path());

    let http_port = hostig_ports::suggest(8082, hostig_ports::ranges::HTTP.clone()).unwrap();
    let db_port = free_port();
    let stack = make_stack(tmp.path());
    stack
        .php
        .set_settings_for_tests(PhpSettings {
            pool_size: 2,
            health_interval_secs: 1,
            backoff_secs: vec![1, 1, 1, 1, 1],
            ..PhpSettings::default()
        })
        .unwrap();

    let http = start_stack(&stack, http_port, db_port);

    let workers = stack.php.status().workers;
    assert!(workers.len() >= 2);
    let victim_id = workers[0].id.clone();
    let victim = workers[0].pid.expect("pid");
    let worker_ports: Vec<u16> = workers.iter().map(|w| w.port).collect();
    hostig_processes::emergency_kill(tmp.path(), &victim_id, victim).expect("matar worker");

    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        if stack.php.crash_restart_count() >= 1 {
            break;
        }
        thread::sleep(Duration::from_millis(200));
    }
    assert!(
        stack.php.crash_restart_count() >= 1,
        "la muerte debe contar para el backoff"
    );

    let (code, body) = http_get(http, "/");
    assert_eq!(code, 200, "Apache debe seguir sirviendo: {body}");
    assert_eq!(stack.php.status().state, PhpState::Running);

    stop_stack(&stack);
    // En Unix el worker es un maestro con un hijo: si el maestro muere de golpe,
    // el hijo no puede quedarse con el puerto tras el stop.
    for port in worker_ports {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut state = check_port(port, None);
        while !matches!(state, Ok(PortState::Libre)) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(100));
            state = check_port(port, None);
        }
        assert!(
            matches!(state, Ok(PortState::Libre)),
            "el puerto {port} del pool debe quedar libre tras el stop: {state:?}"
        );
    }
}

#[test]
fn puerto_http_ocupado_no_lanza_nada() {
    if skip_unless_windows() {
        return;
    }
    allow_job_for_tests();
    let tmp = data_dir();
    // Otros tests de este binario arrancan Apache en 8080-8099 en paralelo: no se
    // puede fijar 8080. Se ocupa el primer puerto libre del rango.
    let (port, listener) = (8080u16..=8099)
        .find_map(|port| {
            TcpListener::bind(("127.0.0.1", port))
                .ok()
                .map(|listener| (port, listener))
        })
        .expect("ningún puerto libre en 8080-8099 para ocupar");
    thread::sleep(Duration::from_millis(50));

    let stack = make_stack(tmp.path());
    let err = stack
        .start_async(StackStartRequest {
            http_port: Some(port),
            ..StackStartRequest::default()
        })
        .expect_err("debe fallar");
    assert!(
        err.message.contains("puerto HTTP ocupado") || err.cause.contains(&port.to_string()),
        "{err:?}"
    );
    assert!(
        err.cause.contains("no se ha lanzado") || err.message.contains("ocupado"),
        "debe dejar claro que no lanzó nada: {err:?}"
    );
    assert!(
        err.action.contains("puerto libre propuesto"),
        "debe proponer otro puerto (definición de hecho, punto 3): {err:?}"
    );
    assert_eq!(stack.db.status().state, DbState::Stopped);
    assert_eq!(stack.php.status().state, PhpState::Stopped);
    assert_eq!(stack.apache.status().state, ApacheState::Stopped);
    drop(listener);
}

#[test]
fn apagado_apache_usa_evento_mpm_winnt() {
    if !cfg!(windows) {
        return;
    }
    assert_eq!(
        hostig_processes::apache::WINDOWS_SHUTDOWN_METHOD,
        "evento ap<PID>_shutdown; TerminateProcess del PID registrado como respaldo"
    );
}

#[test]
fn rewrite_wordpress_index_php_front_controller() {
    if skip_unless_windows() {
        return;
    }
    allow_job_for_tests();
    let tmp = data_dir();
    ensure_stack_runtimes(tmp.path());
    persist_runtime_cache(tmp.path());

    // .htaccess tipo WordPress presente antes del arranque: no debe romper el health
    // (Alias saca /__hostig/health del DocumentRoot).
    let www = tmp.path().join("www").join("default");
    std::fs::create_dir_all(&www).unwrap();
    std::fs::write(
        www.join("index.php"),
        b"<?php echo 'WP-FRONT:' . ($_SERVER['REQUEST_URI'] ?? '');\n",
    )
    .unwrap();
    std::fs::write(
        www.join(".htaccess"),
        b"RewriteEngine On\nRewriteCond %{REQUEST_FILENAME} !-f\nRewriteCond %{REQUEST_FILENAME} !-d\nRewriteRule . /index.php [L]\n",
    )
    .unwrap();

    let http_port = hostig_ports::suggest(8083, hostig_ports::ranges::HTTP.clone()).unwrap();
    let stack = make_stack(tmp.path());
    let http = start_stack(&stack, http_port, free_port());

    let (code, body) = http_body(http, "/mi-articulo/");
    assert_eq!(code, 200, "body={body}");
    assert!(
        body.contains("WP-FRONT:") && body.contains("/mi-articulo/"),
        "debe ejecutar index.php vía rewrite: {body}"
    );

    stop_stack(&stack);
}

#[test]
fn php_extension_case_and_trailing_junk_not_source() {
    if skip_unless_windows() {
        return;
    }
    allow_job_for_tests();
    let tmp = data_dir();
    ensure_stack_runtimes(tmp.path());
    persist_runtime_cache(tmp.path());

    let www = tmp.path().join("www").join("default");
    std::fs::create_dir_all(&www).unwrap();
    let secret = "<?php echo 'SECRET_SOURCE_LEAK';";
    // Windows: crear config.PHP (misma entrada NTFS que .php en muchos volúmenes).
    std::fs::write(www.join("config.PHP"), secret.as_bytes()).unwrap();
    // Nombre con punto final: en NTFS a menudo se normaliza; si el archivo existe, denegar.
    let _ = std::fs::write(www.join("config.php."), secret.as_bytes());

    let http_port = hostig_ports::suggest(8084, hostig_ports::ranges::HTTP.clone()).unwrap();
    let stack = make_stack(tmp.path());
    let http = start_stack(&stack, http_port, free_port());

    let (code_upper, body_upper) = http_body(http, "/config.PHP");
    assert!(
        !body_upper.contains("<?php"),
        "config.PHP no debe devolver fuente: code={code_upper} body={body_upper}"
    );
    // Si se ejecutó como PHP, no hay <?php en la salida; si 403/404, tampoco.
    assert!(
        code_upper == 200 || code_upper == 403 || code_upper == 404,
        "code={code_upper}"
    );

    let (code_dot, body_dot) = http_body(http, "/config.php.");
    assert!(
        !body_dot.contains("<?php"),
        "config.php. no debe devolver fuente: code={code_dot} body={body_dot}"
    );
    assert!(
        code_dot == 403 || code_dot == 404 || code_dot == 200,
        "code={code_dot}"
    );

    stop_stack(&stack);
}

#[test]
fn script_filename_and_script_name_son_el_archivo_real() {
    if skip_unless_windows() {
        return;
    }
    allow_job_for_tests();
    let tmp = data_dir();
    ensure_stack_runtimes(tmp.path());
    persist_runtime_cache(tmp.path());

    let www = tmp.path().join("www").join("default");
    std::fs::create_dir_all(&www).unwrap();
    std::fs::write(
        www.join("probe.php"),
        b"<?php echo 'SF=' . ($_SERVER['SCRIPT_FILENAME'] ?? '') . '|SN=' . ($_SERVER['SCRIPT_NAME'] ?? '');\n",
    )
    .unwrap();

    let http_port = hostig_ports::suggest(8085, hostig_ports::ranges::HTTP.clone()).unwrap();
    let stack = make_stack(tmp.path());
    let http = start_stack(&stack, http_port, free_port());

    let (code, body) = http_body(http, "/probe.php");
    assert_eq!(code, 200, "body={body}");
    assert!(
        body.contains("probe.php") && body.contains("SF="),
        "SCRIPT_FILENAME debe apuntar al archivo real: {body}"
    );
    assert!(
        !body.contains("SF=/C:") && !body.contains("SF=/c:"),
        "SCRIPT_FILENAME no debe llevar barra delante de la unidad: {body}"
    );
    assert!(
        body.contains("SN=/probe.php") || body.contains("SN=\\probe.php"),
        "SCRIPT_NAME debe ser /probe.php: {body}"
    );
    assert!(
        !body.contains("fcgi-router"),
        "no debe usar el router legado: {body}"
    );

    stop_stack(&stack);
}

#[test]
fn extensiones_de_wordpress_y_laravel_cargadas() {
    if skip_unless_windows() {
        return;
    }
    allow_job_for_tests();
    let tmp = data_dir();
    ensure_stack_runtimes(tmp.path());
    persist_runtime_cache(tmp.path());

    let www = tmp.path().join("www").join("default");
    std::fs::create_dir_all(&www).unwrap();
    std::fs::write(
        www.join("ext.php"),
        b"<?php $e = ['pdo_mysql','mysqli','mbstring','openssl','curl','fileinfo','gd','intl','zip','exif','sodium','pdo_sqlite','sqlite3','sockets','bcmath','ctype','dom','xml','tokenizer'];\n\
echo 'FALTAN=' . implode(',', array_filter($e, fn($x) => !extension_loaded($x))) . '|TZ=' . date_default_timezone_get() . '|OPCACHE=' . (function_exists('opcache_get_status') && opcache_get_status(false) ? 'on' : 'off');\n",
    )
    .unwrap();

    let http_port = hostig_ports::suggest(8086, hostig_ports::ranges::HTTP.clone()).unwrap();
    let stack = make_stack(tmp.path());
    let http = start_stack(&stack, http_port, free_port());

    let (code, body) = http_body(http, "/ext.php");
    assert_eq!(code, 200, "body={body}");
    assert!(body.contains("FALTAN=|"), "extensiones sin cargar: {body}");
    assert!(
        !body.contains("Warning") && !body.contains("Unable to load"),
        "PHP avisó al cargar extensiones: {body}"
    );
    assert!(!body.contains("TZ=|"), "sin zona horaria: {body}");
    assert!(body.contains("OPCACHE=on"), "OPcache desactivada: {body}");

    stop_stack(&stack);
}

#[test]
fn proyectos_en_su_dominio_localhost() {
    if skip_unless_windows() {
        return;
    }
    // Cuenta reinicios de PHP: sin otros tests de pila en paralelo.
    let _guard = test_lock();
    allow_job_for_tests();
    let tmp = data_dir();
    ensure_stack_runtimes(tmp.path());
    persist_runtime_cache(tmp.path());

    let http_port = hostig_ports::suggest(8087, hostig_ports::ranges::HTTP.clone()).unwrap();
    let stack = make_stack(tmp.path());
    let http = start_stack(&stack, http_port, free_port());

    // 1. Crear un proyecto con base: Apache lo publica sin parar la pila.
    let created = stack.create_project("blog", true).expect("crear blog");
    let db = created.db.expect("credenciales de la base");
    assert_eq!(db.database, "blog");
    assert_eq!(
        created.project.url.as_deref(),
        Some(format!("http://blog.localhost:{http}/").as_str())
    );
    let blog = tmp.path().join("www").join("blog");
    std::fs::write(
        blog.join("db.php"),
        format!(
            "<?php $m = new mysqli('127.0.0.1', '{u}', '{p}', '{d}', {port}); \
             echo 'DB=' . $m->query('SELECT DATABASE()')->fetch_row()[0] . '|ROOT=' . $_SERVER['DOCUMENT_ROOT'];",
            u = db.user,
            p = db.password,
            d = db.database,
            port = db.port
        ),
    )
    .unwrap();
    let (code, body) = http_body_host_eventually(
        http,
        "blog.localhost",
        "/",
        "<h1>blog</h1>",
        Duration::from_secs(30),
    );
    assert_eq!(code, 200, "{body}");
    assert!(body.contains("<h1>blog</h1>"), "{body}");
    let (code, body) = http_body_host_eventually(
        http,
        "blog.localhost",
        "/db.php",
        "DB=",
        Duration::from_secs(10),
    );
    assert_eq!(code, 200, "{body}");
    assert!(
        body.contains("DB=blog|"),
        "el usuario del proyecto entra en su base: {body}"
    );
    assert!(
        body.replace('\\', "/").contains("/www/blog"),
        "DOCUMENT_ROOT del proyecto: {body}"
    );

    // 2. Un Laravel (public/index.php) copiado a mano mientras todo está en marcha.
    let tienda = tmp.path().join("www").join("tienda").join("public");
    std::fs::create_dir_all(&tienda).unwrap();
    std::fs::write(tienda.join("index.php"), b"<?php echo 'LARAVEL-PUBLIC';").unwrap();
    let (code, body) = http_body_host_eventually(
        http,
        "tienda.localhost",
        "/",
        "LARAVEL-PUBLIC",
        Duration::from_secs(30),
    );
    assert_eq!(code, 200, "{body}");
    assert!(body.contains("LARAVEL-PUBLIC"), "{body}");

    // 3. Subdominio del proyecto y el sitio por defecto, intactos.
    let (code, body) = http_body_host_eventually(
        http,
        "www.blog.localhost",
        "/",
        "<h1>blog</h1>",
        Duration::from_secs(10),
    );
    assert_eq!(code, 200, "{body}");
    assert!(body.contains("<h1>blog</h1>"), "{body}");
    let (code, _) = http_body(http, "/__hostig/health");
    assert_eq!(code, 200);
    assert_eq!(stack.php.crash_restart_count(), 0);

    let report = stack.projects();
    let names: Vec<_> = report.projects.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["blog", "tienda"]);

    // 4. HTTPS con la CA de Hostig: el certificado vale para cada proyecto.
    let apache = stack.apache.status();
    match apache.https_port {
        Some(https) => {
            let ca = tmp.path().join("ca").join("hostig-ca.crt");
            for (host, expect) in [
                ("blog.localhost", "<h1>blog</h1>"),
                ("www.blog.localhost", "<h1>blog</h1>"),
                ("tienda.localhost", "LARAVEL-PUBLIC"),
                ("localhost", "Hostig"),
            ] {
                let body = https_body(https, &ca, host, "/")
                    .unwrap_or_else(|e| panic!("https {host}: {e}"));
                assert!(body.starts_with("HTTP/1.1 200"), "https {host}: {body}");
                assert!(body.contains(expect), "https {host}: {body}");
            }
            assert_eq!(
                report.projects[0].https_url.as_deref(),
                Some(format!("https://blog.localhost:{https}/").as_str())
            );
        }
        None => panic!("sin HTTPS: {}", apache.https_error.unwrap_or_default()),
    }
    assert_eq!(report.projects[0].database.as_deref(), Some("blog"));
    assert!(report.projects[1].public_dir);

    stop_stack(&stack);
}

#[test]
fn subcarpeta_con_index_php_propio() {
    if skip_unless_windows() {
        return;
    }
    allow_job_for_tests();
    let tmp = data_dir();
    ensure_stack_runtimes(tmp.path());
    persist_runtime_cache(tmp.path());

    let sub = tmp.path().join("www").join("default").join("tienda");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(sub.join("index.php"), b"<?php echo 'SUBDIR-OK';\n").unwrap();

    let http_port = hostig_ports::suggest(8086, hostig_ports::ranges::HTTP.clone()).unwrap();
    let stack = make_stack(tmp.path());
    let http = start_stack(&stack, http_port, free_port());

    let (code, body) = http_body(http, "/tienda/");
    assert_eq!(code, 200, "body={body}");
    assert!(body.contains("SUBDIR-OK"), "body={body}");

    stop_stack(&stack);
}

/// Caso habitual XAMPP: WordPress en subcarpeta con permalinks, raíz con su
/// propio front controller, y denegación de `.php` con espacio final.
#[test]
fn wordpress_en_subcarpeta_no_roba_la_raiz() {
    if skip_unless_windows() {
        return;
    }
    allow_job_for_tests();
    let tmp = data_dir();
    ensure_stack_runtimes(tmp.path());
    persist_runtime_cache(tmp.path());

    let www = tmp.path().join("www").join("default");
    let blog = www.join("blog");
    std::fs::create_dir_all(&blog).unwrap();
    std::fs::write(www.join("index.php"), b"<?php echo 'ROOT';\n").unwrap();
    std::fs::write(
        www.join(".htaccess"),
        b"RewriteEngine On\nRewriteCond %{REQUEST_FILENAME} !-f\nRewriteCond %{REQUEST_FILENAME} !-d\nRewriteRule . /index.php [L]\n",
    )
    .unwrap();
    std::fs::write(
        blog.join("index.php"),
        b"<?php echo 'BLOG:' . ($_SERVER['REQUEST_URI'] ?? '');\n",
    )
    .unwrap();
    std::fs::write(
        blog.join(".htaccess"),
        b"RewriteEngine On\nRewriteBase /blog/\nRewriteCond %{REQUEST_FILENAME} !-f\nRewriteCond %{REQUEST_FILENAME} !-d\nRewriteRule . /blog/index.php [L]\n",
    )
    .unwrap();
    let secret = "<?php echo 'SECRET_SOURCE_LEAK';";
    std::fs::write(www.join("config.php"), secret.as_bytes()).unwrap();

    let http_port = hostig_ports::suggest(8088, hostig_ports::ranges::HTTP.clone()).unwrap();
    let stack = make_stack(tmp.path());
    let http = start_stack(&stack, http_port, free_port());

    let (code_blog, body_blog) = http_body(http, "/blog/mi-articulo/");
    assert_eq!(code_blog, 200, "body={body_blog}");
    assert!(
        body_blog.contains("BLOG:/blog/mi-articulo/"),
        "permalink de subcarpeta debe ejecutar blog/index.php: {body_blog}"
    );
    assert!(
        !body_blog.contains("ROOT"),
        "nunca debe caer en el index de la raíz: {body_blog}"
    );

    let (code_root, body_root) = http_body(http, "/mi-articulo/");
    assert_eq!(code_root, 200, "body={body_root}");
    assert!(
        body_root.contains("ROOT"),
        "permalink de la raíz debe ejecutar index.php raíz: {body_root}"
    );

    let (code_space, body_space) = http_body(http, "/config.php%20");
    assert!(
        !body_space.contains("<?php") && !body_space.contains("SECRET_SOURCE_LEAK"),
        "config.php con espacio final no debe devolver fuente: code={code_space} body={body_space}"
    );
    assert!(
        code_space == 403 || code_space == 404,
        "esperado 403/404 para .php con espacio: code={code_space} body={body_space}"
    );

    stop_stack(&stack);
}

/// Sin .htaccess en la subcarpeta: un fichero inexistente es 404, no el index.
#[test]
fn subcarpeta_sin_htaccess_inexistente_es_404() {
    if skip_unless_windows() {
        return;
    }
    allow_job_for_tests();
    let tmp = data_dir();
    ensure_stack_runtimes(tmp.path());
    persist_runtime_cache(tmp.path());

    let docs = tmp.path().join("www").join("default").join("docs");
    std::fs::create_dir_all(&docs).unwrap();
    std::fs::write(docs.join("index.php"), b"<?php echo 'DOCS-INDEX';\n").unwrap();

    let http_port = hostig_ports::suggest(8089, hostig_ports::ranges::HTTP.clone()).unwrap();
    let stack = make_stack(tmp.path());
    let http = start_stack(&stack, http_port, free_port());

    let (code, body) = http_body(http, "/docs/falta.png");
    assert_eq!(code, 404, "body={body}");
    assert!(
        !body.contains("DOCS-INDEX"),
        "no debe ejecutar index.php de la subcarpeta: {body}"
    );

    stop_stack(&stack);
}

/// WordPress a dos niveles de profundidad con RewriteBase propio.
#[test]
fn wordpress_a_dos_niveles_con_rewritebase() {
    if skip_unless_windows() {
        return;
    }
    allow_job_for_tests();
    let tmp = data_dir();
    ensure_stack_runtimes(tmp.path());
    persist_runtime_cache(tmp.path());

    let shop = tmp
        .path()
        .join("www")
        .join("default")
        .join("clientes")
        .join("tienda");
    std::fs::create_dir_all(&shop).unwrap();
    std::fs::write(
        shop.join("index.php"),
        b"<?php echo 'TIENDA:' . ($_SERVER['REQUEST_URI'] ?? '');\n",
    )
    .unwrap();
    std::fs::write(
        shop.join(".htaccess"),
        b"RewriteEngine On\nRewriteBase /clientes/tienda/\nRewriteCond %{REQUEST_FILENAME} !-f\nRewriteCond %{REQUEST_FILENAME} !-d\nRewriteRule . /clientes/tienda/index.php [L]\n",
    )
    .unwrap();

    let http_port = hostig_ports::suggest(8090, hostig_ports::ranges::HTTP.clone()).unwrap();
    let stack = make_stack(tmp.path());
    let http = start_stack(&stack, http_port, free_port());

    let (code, body) = http_body(http, "/clientes/tienda/producto/");
    assert_eq!(code, 200, "body={body}");
    assert!(
        body.contains("TIENDA:/clientes/tienda/producto/"),
        "debe ejecutar el index.php de la tienda: {body}"
    );

    stop_stack(&stack);
}

/// Front controller distinto de index.php vía .htaccess.
#[test]
fn htaccess_front_controller_app_php() {
    if skip_unless_windows() {
        return;
    }
    allow_job_for_tests();
    let tmp = data_dir();
    ensure_stack_runtimes(tmp.path());
    persist_runtime_cache(tmp.path());

    let www = tmp.path().join("www").join("default");
    std::fs::create_dir_all(&www).unwrap();
    std::fs::write(
        www.join("app.php"),
        b"<?php echo 'APP:' . ($_SERVER['REQUEST_URI'] ?? '');\n",
    )
    .unwrap();
    std::fs::write(
        www.join(".htaccess"),
        b"RewriteEngine On\nRewriteCond %{REQUEST_FILENAME} !-f\nRewriteCond %{REQUEST_FILENAME} !-d\nRewriteRule ^ app.php [L]\n",
    )
    .unwrap();

    let http_port = hostig_ports::suggest(8091, hostig_ports::ranges::HTTP.clone()).unwrap();
    let stack = make_stack(tmp.path());
    let http = start_stack(&stack, http_port, free_port());

    let (code, body) = http_body(http, "/ruta/amiga/");
    assert_eq!(code, 200, "body={body}");
    assert!(
        body.contains("APP:/ruta/amiga/"),
        "debe ejecutar app.php: {body}"
    );

    stop_stack(&stack);
}

#[test]
fn health_usa_usuario_dedicado_no_root() {
    if skip_unless_windows() {
        return;
    }
    allow_job_for_tests();
    let tmp = data_dir();
    ensure_stack_runtimes(tmp.path());
    persist_runtime_cache(tmp.path());

    let http_port = hostig_ports::suggest(8087, hostig_ports::ranges::HTTP.clone()).unwrap();
    let stack = make_stack(tmp.path());
    let _ = start_stack(&stack, http_port, free_port());

    let health = std::fs::read_to_string(
        tmp.path()
            .join("apache")
            .join("apache-default")
            .join("hostig")
            .join("health.php"),
    )
    .expect("health.php");
    assert!(
        health.contains("hostig_health"),
        "debe usar hostig_health: {health}"
    );
    assert!(!health.contains("'root'"), "no debe embeber root: {health}");
    assert!(
        tmp.path()
            .join("instances")
            .join("mariadb-11.4")
            .join("health.password")
            .is_file(),
        "debe existir health.password"
    );

    stop_stack(&stack);
}

/// stop + start en el mismo supervisor: los avisos de salida de los workers del
/// primer ciclo no deben tomarse por caídas de los nuevos (antes se relanzaban y
/// los workers vivos quedaban huérfanos tras el segundo stop).
#[test]
fn segundo_ciclo_no_deja_php_cgi_huerfanos() {
    if skip_unless_windows() {
        return;
    }
    let _guard = test_lock();
    allow_job_for_tests();
    let tmp = data_dir();
    ensure_stack_runtimes(tmp.path());
    persist_runtime_cache(tmp.path());

    let http_port = hostig_ports::suggest(8080, hostig_ports::ranges::HTTP.clone()).unwrap_or(8080);
    let db_port = free_port();
    let stack = make_stack(tmp.path());
    start_stack(&stack, http_port, db_port);
    stop_stack(&stack);

    start_stack(&stack, http_port, db_port);
    // Margen para que el vigilante procese lo que hubiera en el canal.
    thread::sleep(Duration::from_secs(3));
    assert_eq!(
        stack.php.crash_restart_count(),
        0,
        "los avisos del ciclo anterior no son caídas"
    );
    let pids: Vec<u32> = stack
        .php
        .status()
        .workers
        .iter()
        .filter_map(|w| w.pid)
        .collect();
    assert_eq!(pids.len(), 2, "el pool debe tener sus 2 workers");
    stop_stack(&stack);
    thread::sleep(Duration::from_secs(1));
    for pid in pids {
        assert!(
            !hostig_ipc::process_is_running(pid),
            "php-cgi {pid} sigue vivo tras el stop"
        );
    }
}
