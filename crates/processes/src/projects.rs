//! Proyectos: cada carpeta de `www/` (menos `default`) es un sitio con su propio
//! dominio `http://<nombre>.localhost:<puerto>` (fase 2).
//!
//! `*.localhost` lo resuelven los navegadores a la propia máquina (RFC 6761), sin
//! tocar el archivo hosts ni pedir administrador. Apache tiene un VirtualHost por
//! proyecto; el vigilante de Apache vuelve a generar la configuración y reinicia
//! Apache cuando cambian las carpetas.

use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::error::{ProcessError, Result};

/// Carpeta del sitio por defecto (127.0.0.1 y localhost).
pub const DEFAULT_SITE: &str = "default";

const PROJECT_INDEX: &str = include_str!("../../../templates/apache/project-index.php.template");

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Project {
    /// Nombre de la carpeta, que es también el subdominio.
    pub name: String,
    /// Carpeta del proyecto.
    pub dir: PathBuf,
    /// Lo que sirve Apache: la carpeta o su `public/` (Laravel, Symfony).
    pub document_root: PathBuf,
    /// `true` si se sirve `public/`.
    pub public_dir: bool,
}

impl Project {
    pub fn host(&self) -> String {
        format!("{}.localhost", self.name)
    }

    pub fn https_url(&self, https_port: u16) -> String {
        if https_port == 443 {
            format!("https://{}/", self.host())
        } else {
            format!("https://{}:{https_port}/", self.host())
        }
    }

    pub fn url(&self, http_port: u16) -> String {
        if http_port == 80 {
            format!("http://{}/", self.host())
        } else {
            format!("http://{}:{http_port}/", self.host())
        }
    }
}

/// Carpeta `www/` de los datos de Hostig.
pub fn www_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("www")
}

/// Un nombre de proyecto válido es una etiqueta DNS en minúsculas: letras, cifras
/// y guiones (no al principio ni al final), hasta 63 caracteres. `default` está
/// reservado para el sitio por defecto.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 63
        && name != DEFAULT_SITE
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !name.starts_with('-')
        && !name.ends_with('-')
}

/// Proyectos de `www/`, por nombre. Las carpetas con un nombre que no vale como
/// subdominio (mayúsculas, espacios, acentos) se ignoran: `invalid_folders` las
/// lista para avisar.
pub fn list(data_dir: &Path) -> Vec<Project> {
    let www = www_dir(data_dir);
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(&www) else {
        return out;
    };
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if !valid_name(&name) {
            continue;
        }
        let dir = entry.path();
        let (document_root, public_dir) = document_root_of(&dir);
        out.push(Project {
            name,
            dir,
            document_root,
            public_dir,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Carpetas de `www/` que no son proyectos por su nombre.
pub fn invalid_folders(data_dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(www_dir(data_dir)) else {
        return vec![];
    };
    let mut out: Vec<String> = entries
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n != DEFAULT_SITE && !valid_name(n))
        .collect();
    out.sort();
    out
}

/// Laravel y Symfony sirven `public/`: si hay `public/index.php` y no hay
/// `index.php` en la raíz del proyecto, el DocumentRoot es `public/`.
fn document_root_of(dir: &Path) -> (PathBuf, bool) {
    let public = dir.join("public");
    if public.join("index.php").is_file() && !dir.join("index.php").is_file() {
        (public, true)
    } else {
        (dir.to_path_buf(), false)
    }
}

/// Huella de los proyectos para saber si hay que regenerar la configuración.
pub fn signature(projects: &[Project]) -> String {
    projects
        .iter()
        .map(|p| format!("{}={}", p.name, p.document_root.display()))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Crea `www/<nombre>/` con una página de inicio. Falla si el nombre no vale o
/// la carpeta ya existe.
pub fn create(data_dir: &Path, name: &str) -> Result<Project> {
    if !valid_name(name) {
        return Err(ProcessError::new(
            "nombre de proyecto no válido",
            format!("«{name}» no sirve como subdominio"),
            "usa minúsculas, cifras y guiones (p. ej. mi-web), sin espacios ni acentos",
        ));
    }
    let dir = www_dir(data_dir).join(name);
    if dir.exists() {
        return Err(ProcessError::new(
            "el proyecto ya existe",
            dir.display().to_string(),
            "elige otro nombre o usa el que ya tienes",
        ));
    }
    fs::create_dir_all(&dir)?;
    fs::write(
        dir.join("index.php"),
        PROJECT_INDEX.replace("{{NAME}}", name).as_bytes(),
    )?;
    let (document_root, public_dir) = document_root_of(&dir);
    Ok(Project {
        name: name.to_string(),
        dir,
        document_root,
        public_dir,
    })
}

/// Nombre de base de datos y usuario para un proyecto: el nombre con `_` en vez
/// de `-` (un guion obliga a citar el identificador en SQL).
pub fn db_identifier(name: &str) -> String {
    name.replace('-', "_")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nombres_validos() {
        for ok in ["blog", "mi-web", "cliente2", "a", &"x".repeat(63)] {
            assert!(valid_name(ok), "{ok}");
        }
        for ko in [
            "",
            "default",
            "Mi-Web",
            "mi web",
            "-web",
            "web-",
            "web.local",
            "café",
            "a_b",
            &"x".repeat(64),
        ] {
            assert!(!valid_name(ko), "{ko}");
        }
    }

    #[test]
    fn lista_proyectos_y_detecta_public() {
        let dir = tempfile::tempdir().unwrap();
        let www = www_dir(dir.path());
        fs::create_dir_all(www.join("default")).unwrap();
        fs::create_dir_all(www.join("blog")).unwrap();
        fs::create_dir_all(www.join("tienda").join("public")).unwrap();
        fs::write(www.join("tienda").join("public").join("index.php"), "<?php").unwrap();
        fs::create_dir_all(www.join("Mal Nombre")).unwrap();
        fs::write(www.join("suelto.php"), "<?php").unwrap();

        let projects = list(dir.path());
        let names: Vec<_> = projects.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["blog", "tienda"]);
        assert!(!projects[0].public_dir);
        assert!(projects[1].public_dir);
        assert!(projects[1].document_root.ends_with("public"));
        assert_eq!(invalid_folders(dir.path()), ["Mal Nombre"]);
        assert_eq!(projects[0].url(8080), "http://blog.localhost:8080/");
        assert_eq!(projects[0].url(80), "http://blog.localhost/");
    }

    #[test]
    fn crear_proyecto() {
        let dir = tempfile::tempdir().unwrap();
        let project = create(dir.path(), "mi-web").unwrap();
        let index = fs::read_to_string(project.dir.join("index.php")).unwrap();
        assert!(index.contains("mi-web"));
        assert!(create(dir.path(), "mi-web").is_err(), "ya existe");
        assert!(create(dir.path(), "Mi Web").is_err(), "nombre no válido");
        assert_eq!(db_identifier("mi-web"), "mi_web");
    }

    #[test]
    fn huella_cambia_con_las_carpetas() {
        let dir = tempfile::tempdir().unwrap();
        let before = signature(&list(dir.path()));
        create(dir.path(), "blog").unwrap();
        assert_ne!(before, signature(&list(dir.path())));
    }
}
