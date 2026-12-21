//! Base de datos y usuario propios de un proyecto (fase 2).
//!
//! El proyecto no usa root: `<proyecto>` con todos los privilegios solo sobre su
//! base, para `127.0.0.1` y `localhost`. La contraseña se guarda fuera de `www/`
//! (`projects/<nombre>.db.toml`, solo legible por el usuario) y se devuelve una
//! vez para que la ventana la muestre.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

use crate::error::{ProcessError, Result};
use crate::mariadb::config::InstancePaths;
use crate::mariadb::health_user::mariadb_client;
use crate::mariadb::init::generate_password;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProjectDb {
    pub database: String,
    pub user: String,
    pub password: String,
    pub host: String,
    pub port: u16,
}

/// `projects/<nombre>.db.toml` en la carpeta de datos.
pub fn project_db_file(data_dir: &Path, project: &str) -> PathBuf {
    data_dir.join("projects").join(format!("{project}.db.toml"))
}

/// Credenciales guardadas de un proyecto, si tiene base.
pub fn load_project_db(data_dir: &Path, project: &str) -> Option<ProjectDb> {
    let text = fs::read_to_string(project_db_file(data_dir, project)).ok()?;
    toml::from_str(&text).ok()
}

/// Crea (o reutiliza) la base y el usuario del proyecto. `identifier` ya viene
/// saneado (`[a-z0-9_]`).
pub fn ensure_project_db(
    paths: &InstancePaths,
    data_dir: &Path,
    version: &str,
    port: u16,
    project: &str,
    identifier: &str,
) -> Result<ProjectDb> {
    if !identifier
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        || identifier.is_empty()
        || identifier.len() > 63
    {
        return Err(ProcessError::new(
            "nombre de base no válido",
            identifier.to_string(),
            "usa el nombre de un proyecto válido",
        ));
    }
    if !paths.admin_cnf.is_file() {
        return Err(ProcessError::new(
            "MariaDB no está lista",
            format!("falta {}", paths.admin_cnf.display()),
            "arranca Hostig antes de crear la base",
        ));
    }
    let existing = load_project_db(data_dir, project);
    let password = existing
        .as_ref()
        .map(|db| db.password.clone())
        .unwrap_or_else(generate_password);
    let db = ProjectDb {
        database: identifier.to_string(),
        user: identifier.to_string(),
        password,
        host: "127.0.0.1".into(),
        port,
    };

    // La contraseña sale de generate_password (hex): no hay que escaparla.
    let mut sql = format!(
        "CREATE DATABASE IF NOT EXISTS `{d}` CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci;",
        d = db.database
    );
    for host in ["127.0.0.1", "localhost"] {
        sql.push_str(&format!(
            "CREATE USER IF NOT EXISTS '{u}'@'{host}' IDENTIFIED BY '{p}';\
             ALTER USER '{u}'@'{host}' IDENTIFIED BY '{p}';\
             GRANT ALL PRIVILEGES ON `{d}`.* TO '{u}'@'{host}';",
            u = db.user,
            p = db.password,
            d = db.database,
        ));
    }

    let client = mariadb_client(data_dir, version)?;
    let output = Command::new(&client)
        .arg(format!(
            "--defaults-extra-file={}",
            paths.admin_cnf.display()
        ))
        .arg("--protocol=tcp")
        .arg("-h")
        .arg("127.0.0.1")
        .arg("-P")
        .arg(port.to_string())
        .arg("-e")
        .arg(&sql)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| {
            ProcessError::new(
                "no se pudo crear la base del proyecto",
                error.to_string(),
                "revisa que MariaDB esté en marcha",
            )
        })?;
    if !output.status.success() {
        return Err(ProcessError::new(
            "MariaDB rechazó crear la base del proyecto",
            String::from_utf8_lossy(&output.stderr).trim().to_string(),
            "revisa el error log de MariaDB",
        ));
    }

    let file = project_db_file(data_dir, project);
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent)?;
    }
    let text = toml::to_string(&db).map_err(|error| {
        ProcessError::new(
            "no se pudieron guardar las credenciales",
            error.to_string(),
            "revisa la carpeta de datos",
        )
    })?;
    fs::write(&file, text.as_bytes())?;
    hostig_ipc::restrict_to_user_and_system(&file).map_err(|error| {
        ProcessError::new(
            "no se pudieron fijar permisos de las credenciales",
            error.to_string(),
            "revisa la ACL del usuario actual",
        )
    })?;
    Ok(db)
}
