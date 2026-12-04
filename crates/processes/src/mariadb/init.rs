use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::error::{ProcessError, Result};
use crate::mariadb::config::{write_admin_cnf, write_my_ini, InstancePaths};

/// Localiza `bin/` del runtime MariaDB instalado (busca mariadbd.exe / mariadbd).
/// No asume un nombre de carpeta de versión fijo: prueba `bin/` en la raíz y un nivel.
pub fn find_mariadb_bin(runtime_root: &Path) -> Result<PathBuf> {
    let direct = runtime_root.join("bin");
    if exe_in(&direct, "mariadbd").is_some() {
        return Ok(direct);
    }
    if let Ok(entries) = fs::read_dir(runtime_root) {
        for entry in entries.flatten() {
            let bin = entry.path().join("bin");
            if exe_in(&bin, "mariadbd").is_some() {
                return Ok(bin);
            }
        }
    }
    Err(ProcessError::new(
        "binarios MariaDB no encontrados",
        format!("no hay mariadbd bajo {}", runtime_root.display()),
        "instala mariadb del catálogo con hostig runtimes install",
    ))
}

pub fn exe_in(bin: &Path, name: &str) -> Option<PathBuf> {
    let with_exe = bin.join(format!("{name}.exe"));
    if with_exe.is_file() {
        return Some(with_exe);
    }
    let plain = bin.join(name);
    if plain.is_file() {
        return Some(plain);
    }
    None
}

pub fn basedir_from_bin(bin: &Path) -> PathBuf {
    bin.parent().unwrap_or(bin).to_path_buf()
}

/// Inicializa el datadir si está vacío. En Windows usa `mariadb-install-db.exe`.
///
/// Observación (Windows): `mariadb-install-db.exe` escribe su propio `my.ini`
/// dentro del datadir (y puede anexar port/datadir). Tras la init, Hostig
/// elimina ese `data/my.ini` y deja como única configuración efectiva
/// `instances/{id}/my.ini`, pasada siempre como primer argumento
/// `--defaults-file=...` a `mariadbd`.
pub fn ensure_initialized(
    paths: &InstancePaths,
    runtime_root: &Path,
    port: u16,
    password: &str,
) -> Result<()> {
    paths.ensure_dirs()?;
    let bin = find_mariadb_bin(runtime_root)?;
    let basedir = basedir_from_bin(&bin);
    write_my_ini(paths, &basedir, port)?;
    write_admin_cnf(paths, port, password)?;

    if datadir_has_mysql_system(paths) {
        remove_datadir_my_ini(paths)?;
        return Ok(());
    }

    run_install_db(paths, &bin, &basedir, port, password)?;

    remove_datadir_my_ini(paths)?;
    // Reescribimos nuestra config por si install-db tocó algo fuera.
    write_my_ini(paths, &basedir, port)?;
    Ok(())
}

/// Windows: `mariadb-install-db.exe` con `--password` (mecanismo del publicador).
/// No registramos servicio (`--service` omitido).
#[cfg(windows)]
fn run_install_db(
    paths: &InstancePaths,
    bin: &Path,
    _basedir: &Path,
    port: u16,
    password: &str,
) -> Result<()> {
    let install_db = exe_in(bin, "mariadb-install-db").ok_or_else(|| {
        ProcessError::new(
            "mariadb-install-db ausente",
            format!("no está en {}", bin.display()),
            "reinstala el runtime MariaDB del catálogo",
        )
    })?;
    let status = Command::new(&install_db)
        .arg(format!("--datadir={}", paths.datadir.display()))
        .arg(format!("--password={password}"))
        .arg(format!("--port={port}"))
        .status()
        .map_err(|error| {
            ProcessError::new(
                "falló mariadb-install-db",
                error.to_string(),
                "revisa el runtime y el datadir vacío",
            )
        })?;
    if !status.success() {
        return Err(ProcessError::new(
            "mariadb-install-db terminó con error",
            format!("código {status}"),
            "borra instances/{id}/data si quedó a medias y reintenta",
        ));
    }
    Ok(())
}

/// SQL que deja root con contraseña solo en localhost, 127.0.0.1 y ::1, y quita
/// usuarios anónimos y root de otros hosts. Con `skip-name-resolve`, la conexión
/// TCP de `admin.cnf` (127.0.0.1) usa `root@127.0.0.1`.
#[cfg(unix)]
pub fn root_password_sql(password: &str) -> String {
    let pw = password.replace('\\', "\\\\").replace('\'', "\\'");
    let mut sql = String::from(
        "DELETE FROM mysql.global_priv WHERE User='';\n\
         DELETE FROM mysql.global_priv WHERE User='root' AND Host NOT IN ('localhost','127.0.0.1','::1');\n\
         FLUSH PRIVILEGES;\n",
    );
    for host in ["localhost", "127.0.0.1", "::1"] {
        sql.push_str(&format!(
            "CREATE USER IF NOT EXISTS 'root'@'{host}' IDENTIFIED BY '{pw}';\n\
             ALTER USER 'root'@'{host}' IDENTIFIED BY '{pw}';\n\
             GRANT ALL PRIVILEGES ON *.* TO 'root'@'{host}' WITH GRANT OPTION;\n"
        ));
    }
    sql
}

/// Linux y macOS: el script `scripts/mariadb-install-db` del bintar. No admite
/// `--password`: la contraseña va en un SQL (`--extra-file`) que se escribe con
/// permisos 0600 dentro de la instancia y se borra al terminar, para no dejarla
/// en la línea de comandos.
#[cfg(unix)]
fn run_install_db(
    paths: &InstancePaths,
    bin: &Path,
    basedir: &Path,
    _port: u16,
    password: &str,
) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;

    let script = basedir.join("scripts").join("mariadb-install-db");
    let install_db = if script.is_file() {
        script
    } else {
        exe_in(bin, "mariadb-install-db").ok_or_else(|| {
            ProcessError::new(
                "mariadb-install-db ausente",
                format!("no está en {} ni en scripts/", bin.display()),
                "reinstala el runtime MariaDB del catálogo",
            )
        })?
    };

    let sql_path = paths.root.join("init-root.sql");
    let _ = fs::remove_file(&sql_path);
    {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&sql_path)?;
        file.write_all(root_password_sql(password).as_bytes())?;
    }
    let log_path = paths.root.join("logs").join("install-db.log");
    let log = fs::File::create(&log_path)?;
    let mut command = Command::new(&install_db);
    command
        .arg(format!("--defaults-file={}", paths.my_ini.display()))
        .arg(format!("--basedir={}", basedir.display()))
        .arg(format!("--datadir={}", paths.datadir.display()))
        .arg("--auth-root-authentication-method=normal")
        .arg("--skip-test-db")
        .arg(format!("--extra-file={}", sql_path.display()))
        .stdout(log.try_clone()?)
        .stderr(log);
    if nix::unistd::geteuid().is_root() {
        command.arg("--user=root");
    }
    let result = command.status();
    let _ = fs::remove_file(&sql_path);
    let status = result.map_err(|error| {
        ProcessError::new(
            "falló mariadb-install-db",
            error.to_string(),
            "revisa el runtime y el datadir vacío",
        )
    })?;
    if !status.success() {
        let full = fs::read_to_string(&log_path).unwrap_or_default();
        if let Some(lib) = super::service::missing_shared_library(&full) {
            return Err(ProcessError::new(
                "MariaDB no puede arrancar: falta una librería del sistema",
                format!("{lib} (mariadb-install-db; ver {})", log_path.display()),
                super::service::library_hint(&lib),
            ));
        }
        let tail: String = fs::read_to_string(&log_path)
            .unwrap_or_default()
            .lines()
            .rev()
            .take(5)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join(" | ");
        return Err(ProcessError::new(
            "mariadb-install-db terminó con error",
            format!("código {status}: {tail}"),
            format!(
                "revisa {}; borra instances/{}/data si quedó a medias y reintenta",
                log_path.display(),
                paths.id
            ),
        ));
    }
    Ok(())
}

fn datadir_has_mysql_system(paths: &InstancePaths) -> bool {
    paths.datadir.join("mysql").is_dir()
}

fn remove_datadir_my_ini(paths: &InstancePaths) -> Result<()> {
    for name in ["my.ini", "my.cnf"] {
        let path = paths.datadir.join(name);
        if path.exists() {
            fs::remove_file(&path)?;
        }
    }
    Ok(())
}

pub fn generate_password() -> String {
    let id = uuid::Uuid::new_v4().simple().to_string();
    let id2 = uuid::Uuid::new_v4().simple().to_string();
    format!("{id}{id2}")[..48].to_string()
}
