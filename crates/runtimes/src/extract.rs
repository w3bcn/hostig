use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};
use zip::ZipArchive;

use crate::error::{Result, RuntimeError};

/// Descomprime el paquete según su extensión (`.zip`, `.tar.gz`, `.tgz`).
/// `exclude` son prefijos de ruta dentro del paquete que no se extraen (p. ej. la
/// suite de tests de MariaDB). Devuelve (ruta relativa, sha256) de cada archivo.
pub fn extract_archive(
    archive: &Path,
    filename: &str,
    dest_dir: &Path,
    exclude: &[String],
) -> Result<Vec<(String, String)>> {
    let lower = filename.to_ascii_lowercase();
    if lower.ends_with(".zip") {
        if !exclude.is_empty() {
            return Err(RuntimeError::new(
                "exclude no admitido en ZIP",
                filename.to_string(),
                "quita exclude de esa entrada del catálogo",
            ));
        }
        extract_zip(archive, dest_dir)
    } else if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
        extract_tar_gz(archive, dest_dir, exclude)
    } else {
        Err(RuntimeError::new(
            "formato de paquete no admitido",
            filename.to_string(),
            "el catálogo solo admite .zip y .tar.gz",
        ))
    }
}

/// Descomprime `zip_path` en `dest_dir`, rechazando zip slip y enlaces fuera del destino.
/// Devuelve la lista (ruta relativa, sha256) de cada archivo regular escrito.
pub fn extract_zip(zip_path: &Path, dest_dir: &Path) -> Result<Vec<(String, String)>> {
    fs::create_dir_all(dest_dir)?;
    let file = File::open(zip_path)?;
    let mut archive = ZipArchive::new(file).map_err(|error| {
        RuntimeError::new(
            "ZIP inválido",
            error.to_string(),
            "borra el temporal y vuelve a descargar el runtime",
        )
    })?;

    let mut files = Vec::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|error| {
            RuntimeError::new(
                "no se pudo leer una entrada del ZIP",
                error.to_string(),
                "vuelve a descargar el paquete",
            )
        })?;
        let raw_name = entry
            .enclosed_name()
            .map(|p| p.to_path_buf())
            .ok_or_else(|| {
                RuntimeError::new(
                    "entrada ZIP rechazada",
                    format!("ruta insegura en el ZIP: {}", entry.name()),
                    "el catálogo no debe apuntar a un ZIP con rutas absolutas o ..",
                )
            })?;

        let target = safe_join(dest_dir, &raw_name)?;

        if entry.is_dir() || entry.name().ends_with('/') {
            fs::create_dir_all(&target)?;
            continue;
        }

        if entry.is_symlink() {
            let mut link = String::new();
            entry.read_to_string(&mut link).map_err(|error| {
                RuntimeError::new(
                    "enlace simbólico ilegible",
                    error.to_string(),
                    "revisa el ZIP del publicador",
                )
            })?;
            let link_path = Path::new(link.trim());
            let resolved = if link_path.is_absolute() {
                link_path.to_path_buf()
            } else {
                target.parent().unwrap_or(dest_dir).join(link_path)
            };
            ensure_within(dest_dir, &resolved)?;
            // En Windows crear symlinks puede pedir privilegios; se materializa como archivo
            // de texto solo si el destino queda dentro. Preferimos rechazar la creación
            // y escribir el contenido del enlace no: copiamos como archivo vacío no.
            // Política: rechazar symlinks (ADR estabilidad). El check de "fuera" ya pasó.
            return Err(RuntimeError::new(
                "ZIP con enlace simbólico",
                format!("{} -> {link}", entry.name()),
                "usa un paquete sin symlinks o un runtime de otra fuente del catálogo",
            ));
        }

        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out = File::create(&target)?;
        let mut hasher = Sha256::new();
        let mut buffer = [0u8; 64 * 1024];
        loop {
            let read = entry.read(&mut buffer).map_err(|error| {
                RuntimeError::new(
                    "error al extraer",
                    error.to_string(),
                    "borra el temporal y reintenta la instalación",
                )
            })?;
            if read == 0 {
                break;
            }
            out.write_all(&buffer[..read])?;
            hasher.update(&buffer[..read]);
        }
        out.flush()?;
        let rel = raw_name.to_string_lossy().replace('\\', "/");
        files.push((rel, hex::encode(hasher.finalize())));
    }
    Ok(files)
}

fn safe_join(base: &Path, relative: &Path) -> Result<PathBuf> {
    if relative.is_absolute() {
        return Err(RuntimeError::new(
            "entrada ZIP rechazada",
            format!("ruta absoluta: {}", relative.display()),
            "el ZIP no puede contener rutas absolutas",
        ));
    }
    let mut out = base.to_path_buf();
    for component in relative.components() {
        match component {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            Component::ParentDir => {
                return Err(RuntimeError::new(
                    "entrada ZIP rechazada",
                    format!("componente .. en {}", relative.display()),
                    "el ZIP no puede usar .. (zip slip)",
                ));
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(RuntimeError::new(
                    "entrada ZIP rechazada",
                    format!("prefijo o raíz en {}", relative.display()),
                    "el ZIP no puede contener rutas absolutas",
                ));
            }
        }
    }
    ensure_within(base, &out)?;
    Ok(out)
}

fn ensure_within(base: &Path, candidate: &Path) -> Result<()> {
    let base_abs = fs::canonicalize(base).unwrap_or_else(|_| base.to_path_buf());
    // candidate puede no existir aún: normalizamos con el padre.
    let check = if candidate.exists() {
        fs::canonicalize(candidate).unwrap_or_else(|_| candidate.to_path_buf())
    } else if let Some(parent) = candidate.parent() {
        let parent_abs = if parent.exists() {
            fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf())
        } else {
            parent.to_path_buf()
        };
        parent_abs.join(candidate.file_name().unwrap_or_default())
    } else {
        candidate.to_path_buf()
    };
    if !check.starts_with(&base_abs) && !candidate.starts_with(base) {
        return Err(RuntimeError::new(
            "entrada ZIP rechazada",
            format!("{} sale de {}", candidate.display(), base.display()),
            "el ZIP no puede escribir fuera del destino",
        ));
    }
    Ok(())
}

fn excluded(relative: &Path, exclude: &[String]) -> bool {
    let rel = relative.to_string_lossy().replace('\\', "/");
    exclude.iter().any(|prefix| {
        let prefix = prefix.trim_end_matches('/');
        rel == prefix || rel.starts_with(&format!("{prefix}/"))
    })
}

fn tar_error(what: &str, error: impl std::fmt::Display) -> RuntimeError {
    RuntimeError::new(
        what,
        error.to_string(),
        "borra el temporal y vuelve a descargar el runtime",
    )
}

/// Descomprime un `.tar.gz` con las mismas reglas que el ZIP: sin rutas absolutas
/// ni `..`. Los enlaces simbólicos se admiten solo si son relativos y apuntan
/// dentro del destino (los tarballs de Linux los usan para las librerías y los
/// alias `mysql*`). Los enlaces duros se copian. Dispositivos y FIFO se rechazan.
/// Se conservan los permisos de ejecución.
pub fn extract_tar_gz(
    archive_path: &Path,
    dest_dir: &Path,
    exclude: &[String],
) -> Result<Vec<(String, String)>> {
    use tar::EntryType;

    fs::create_dir_all(dest_dir)?;
    let file = File::open(archive_path)?;
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(file));
    let mut files = Vec::new();
    // Enlaces (simbólicos y duros) se crean al final, cuando su destino ya existe.
    let mut symlinks: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut hardlinks: Vec<(PathBuf, PathBuf, String)> = Vec::new();

    let entries = archive
        .entries()
        .map_err(|error| tar_error("tar inválido", error))?;
    for entry in entries {
        let mut entry = entry.map_err(|error| tar_error("entrada tar ilegible", error))?;
        let raw_name = entry
            .path()
            .map_err(|error| tar_error("ruta tar ilegible", error))?
            .into_owned();
        if excluded(&raw_name, exclude) {
            continue;
        }
        let target = safe_join(dest_dir, &raw_name)?;
        let kind = entry.header().entry_type();
        match kind {
            EntryType::Directory => {
                fs::create_dir_all(&target)?;
            }
            EntryType::Regular | EntryType::Continuous => {
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent)?;
                }
                let mode = entry.header().mode().unwrap_or(0o644);
                let mut out = File::create(&target)?;
                let mut hasher = Sha256::new();
                let mut buffer = [0u8; 64 * 1024];
                loop {
                    let read = entry
                        .read(&mut buffer)
                        .map_err(|error| tar_error("error al extraer", error))?;
                    if read == 0 {
                        break;
                    }
                    out.write_all(&buffer[..read])?;
                    hasher.update(&buffer[..read]);
                }
                out.flush()?;
                set_mode(&target, mode)?;
                let rel = raw_name.to_string_lossy().replace('\\', "/");
                files.push((rel, hex::encode(hasher.finalize())));
            }
            EntryType::Symlink => {
                let link = entry
                    .link_name()
                    .map_err(|error| tar_error("enlace tar ilegible", error))?
                    .ok_or_else(|| tar_error("enlace sin destino", raw_name.display()))?
                    .into_owned();
                // `has_root` también cubre `/x` en Windows, donde no es «absoluta».
                if link.is_absolute() || link.has_root() {
                    return Err(RuntimeError::new(
                        "tar con enlace absoluto",
                        format!("{} -> {}", raw_name.display(), link.display()),
                        "el paquete no puede enlazar fuera de su carpeta",
                    ));
                }
                let resolved = normalize(&target.parent().unwrap_or(dest_dir).join(&link));
                if !resolved.starts_with(normalize(dest_dir)) {
                    return Err(RuntimeError::new(
                        "tar con enlace fuera del destino",
                        format!("{} -> {}", raw_name.display(), link.display()),
                        "el paquete no puede enlazar fuera de su carpeta",
                    ));
                }
                symlinks.push((target, link));
            }
            EntryType::Link => {
                let link = entry
                    .link_name()
                    .map_err(|error| tar_error("enlace tar ilegible", error))?
                    .ok_or_else(|| tar_error("enlace sin destino", raw_name.display()))?
                    .into_owned();
                let source = safe_join(dest_dir, &link)?;
                let rel = raw_name.to_string_lossy().replace('\\', "/");
                hardlinks.push((target, source, rel));
            }
            EntryType::XGlobalHeader
            | EntryType::XHeader
            | EntryType::GNULongName
            | EntryType::GNULongLink => {}
            other => {
                return Err(RuntimeError::new(
                    "entrada tar no admitida",
                    format!("{} ({other:?})", raw_name.display()),
                    "el paquete no puede contener dispositivos ni FIFO",
                ));
            }
        }
    }

    for (target, source, rel) in hardlinks {
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(&source, &target)?;
        files.push((rel, sha256_of(&target)?));
    }
    for (target, link) in symlinks {
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        make_symlink(&link, &target)?;
    }
    Ok(files)
}

/// Normaliza `.` y `..` sin tocar el disco (el destino puede no existir aún).
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn sha256_of(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher)?;
    Ok(hex::encode(hasher.finalize()))
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    // Sin setuid/setgid/sticky: solo permisos rwx.
    fs::set_permissions(path, fs::Permissions::from_mode(mode & 0o777))?;
    Ok(())
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) -> Result<()> {
    Ok(())
}

#[cfg(unix)]
fn make_symlink(link: &Path, target: &Path) -> Result<()> {
    std::os::unix::fs::symlink(link, target)?;
    Ok(())
}

#[cfg(not(unix))]
fn make_symlink(link: &Path, target: &Path) -> Result<()> {
    Err(RuntimeError::new(
        "tar con enlace simbólico",
        format!("{} -> {}", target.display(), link.display()),
        "los paquetes tar con enlaces son solo para Linux y macOS",
    ))
}

#[cfg(test)]
mod tar_tests {
    use super::*;

    fn build_tar_gz(
        path: &Path,
        build: impl FnOnce(&mut tar::Builder<flate2::write::GzEncoder<File>>),
    ) {
        let file = File::create(path).unwrap();
        let gz = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
        let mut builder = tar::Builder::new(gz);
        build(&mut builder);
        builder.into_inner().unwrap().finish().unwrap();
    }

    fn add_file(
        b: &mut tar::Builder<flate2::write::GzEncoder<File>>,
        name: &str,
        body: &[u8],
        mode: u32,
    ) {
        let mut header = tar::Header::new_gnu();
        header.set_size(body.len() as u64);
        header.set_mode(mode);
        header.set_entry_type(tar::EntryType::Regular);
        header.set_cksum();
        b.append_data(&mut header, name, body).unwrap();
    }

    fn add_link(
        b: &mut tar::Builder<flate2::write::GzEncoder<File>>,
        kind: tar::EntryType,
        name: &str,
        to: &str,
    ) {
        let mut header = tar::Header::new_gnu();
        header.set_size(0);
        header.set_entry_type(kind);
        header.set_mode(0o777);
        b.append_link(&mut header, name, to).unwrap();
    }

    #[test]
    fn extrae_archivos_regulares_en_cualquier_sistema() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = tmp.path().join("p.tar.gz");
        build_tar_gz(&pkg, |b| {
            add_file(b, "top/bin/tool", b"bin", 0o755);
            add_file(b, "top/share/a.txt", b"a", 0o644);
        });
        let dest = tmp.path().join("out");
        let files = extract_archive(&pkg, "p.tar.gz", &dest, &[]).unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(fs::read(dest.join("top/share/a.txt")).unwrap(), b"a");
    }

    // Los paquetes tar con enlaces son solo de Linux y macOS.
    #[cfg(unix)]
    #[test]
    fn extrae_archivos_permisos_enlaces_y_excluye() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = tmp.path().join("p.tar.gz");
        build_tar_gz(&pkg, |b| {
            add_file(b, "top/bin/mariadbd", b"elf", 0o755);
            add_file(b, "top/lib/libx.so.3", b"lib", 0o644);
            add_link(b, tar::EntryType::Symlink, "top/lib/libx.so", "libx.so.3");
            add_link(
                b,
                tar::EntryType::Link,
                "top/bin/mysqld",
                "top/bin/mariadbd",
            );
            add_file(b, "top/mariadb-test/huge.test", b"x", 0o644);
        });
        let dest = tmp.path().join("out");
        let files = extract_archive(&pkg, "p.tar.gz", &dest, &["top/mariadb-test".into()]).unwrap();
        let names: Vec<_> = files.iter().map(|(n, _)| n.as_str()).collect();
        assert!(names.contains(&"top/bin/mariadbd"));
        assert!(names.contains(&"top/bin/mysqld"));
        assert!(!dest.join("top/mariadb-test").exists());
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(dest.join("top/bin/mariadbd"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o111, 0o111, "debe conservar el bit de ejecución");
            assert_eq!(
                fs::read_link(dest.join("top/lib/libx.so")).unwrap(),
                Path::new("libx.so.3")
            );
            assert_eq!(fs::read(dest.join("top/lib/libx.so")).unwrap(), b"lib");
        }
    }

    #[test]
    fn rechaza_enlace_que_sale_del_destino() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = tmp.path().join("p.tar.gz");
        build_tar_gz(&pkg, |b| {
            add_link(b, tar::EntryType::Symlink, "top/evil", "../../etc/passwd");
        });
        let err = extract_archive(&pkg, "p.tar.gz", &tmp.path().join("out"), &[]).unwrap_err();
        assert!(err.message.contains("fuera"), "{err:?}");
    }

    #[test]
    fn rechaza_enlace_absoluto() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = tmp.path().join("p.tar.gz");
        build_tar_gz(&pkg, |b| {
            add_link(b, tar::EntryType::Symlink, "top/evil", "/etc/passwd");
        });
        let err = extract_archive(&pkg, "p.tar.gz", &tmp.path().join("out"), &[]).unwrap_err();
        assert!(err.message.contains("absoluto"), "{err:?}");
    }

    #[test]
    fn rechaza_ruta_con_punto_punto() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = tmp.path().join("p.tar.gz");
        // tar::Builder rechaza `..`: se escribe la cabecera a mano.
        let file = File::create(&pkg).unwrap();
        let gz = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
        let mut b = tar::Builder::new(gz);
        let mut header = tar::Header::new_gnu();
        header.as_gnu_mut().unwrap().name[..12].copy_from_slice(b"../escape.sh");
        header.set_size(1);
        header.set_mode(0o755);
        header.set_entry_type(tar::EntryType::Regular);
        header.set_cksum();
        b.append(&header, &b"x"[..]).unwrap();
        b.into_inner().unwrap().finish().unwrap();
        let err = extract_archive(&pkg, "p.tar.gz", &tmp.path().join("out"), &[]).unwrap_err();
        assert!(err.message.contains("rechazada"), "{err:?}");
    }

    #[test]
    fn formato_desconocido() {
        let tmp = tempfile::tempdir().unwrap();
        let err = extract_archive(&tmp.path().join("x"), "x.rar", tmp.path(), &[]).unwrap_err();
        assert!(err.message.contains("no admitido"));
    }
}
