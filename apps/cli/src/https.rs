//! `hostig https status|trust|untrust`: confiar (o dejar de confiar) en la CA
//! local de Hostig, solo para el usuario actual y sin administrador.
//!
//! - Windows: almacén «Raíz de confianza» del usuario (`certutil -user`). Windows
//!   enseña su propio aviso y es la persona quien acepta. Chrome y Edge lo usan.
//! - Linux: la base NSS del usuario (`~/.pki/nssdb`, la de Chrome y Chromium) y
//!   los perfiles de Firefox, con `certutil` de NSS. El almacén del sistema pide
//!   sudo: Hostig no lo toca y dice el comando.

#[cfg(not(windows))]
use std::path::Path;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde_json::{json, Value};

/// Nombre con el que se guarda la CA en las bases NSS.
#[cfg(not(windows))]
const NSS_NICK: &str = "Hostig CA local";

pub struct Ca {
    pub cert: PathBuf,
    pub sha1: String,
    pub sha256: String,
}

impl Ca {
    pub fn from_value(value: &Value) -> Option<Self> {
        Some(Self {
            cert: PathBuf::from(value.get("cert")?.as_str()?),
            sha1: value.get("sha1")?.as_str()?.to_string(),
            sha256: value.get("sha256")?.as_str()?.to_string(),
        })
    }
}

pub struct Outcome {
    pub ok: bool,
    pub detail: Value,
}

/// certutil sin ventana de consola (la ventana de Hostig no tiene consola). El
/// aviso de seguridad de Windows al instalar una raíz sale igual.
#[cfg(windows)]
fn certutil() -> Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut command = Command::new("certutil");
    command.creation_flags(CREATE_NO_WINDOW);
    command
}

#[cfg(windows)]
pub fn trusted(ca: &Ca) -> Option<bool> {
    let status = certutil()
        .args(["-user", "-store", "Root", &ca.sha1])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .ok()?;
    Some(status.success())
}

#[cfg(windows)]
pub fn trust(ca: &Ca) -> Outcome {
    // Windows muestra «Advertencia de seguridad»: si la persona dice que no,
    // certutil termina con error y no queda nada instalado.
    let output = certutil()
        .args(["-user", "-addstore", "Root"])
        .arg(&ca.cert)
        .stdin(Stdio::null())
        .output();
    match output {
        Ok(out) if out.status.success() && trusted(ca) == Some(true) => Outcome {
            ok: true,
            detail: json!({ "store": "Usuario actual > Entidades de certificación raíz de confianza" }),
        },
        Ok(out) => Outcome {
            ok: false,
            detail: json!({
                "message": "la CA no quedó instalada",
                "cause": String::from_utf8_lossy(&out.stdout).trim().to_string(),
                "action": "acepta el aviso de seguridad de Windows al confiar en la CA",
            }),
        },
        Err(error) => Outcome {
            ok: false,
            detail: json!({
                "message": "no se pudo ejecutar certutil",
                "cause": error.to_string(),
                "action": "importa a mano el certificado de la CA en «Entidades de certificación raíz de confianza» del usuario",
            }),
        },
    }
}

#[cfg(windows)]
pub fn untrust(ca: &Ca) -> Outcome {
    if trusted(ca) != Some(true) {
        return Outcome {
            ok: true,
            detail: json!({ "already": "la CA no estaba instalada" }),
        };
    }
    let ok = certutil()
        .args(["-user", "-delstore", "Root", &ca.sha1])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    Outcome {
        ok: ok && trusted(ca) != Some(true),
        detail: json!({}),
    }
}

/// Bases NSS del usuario: la de Chrome/Chromium y las de los perfiles de Firefox
/// (también el Firefox de snap y de flatpak).
#[cfg(not(windows))]
fn nss_dbs() -> Vec<PathBuf> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return vec![];
    };
    let mut dbs = vec![home.join(".pki").join("nssdb")];
    for firefox in [
        home.join(".mozilla").join("firefox"),
        home.join("snap/firefox/common/.mozilla/firefox"),
        home.join(".var/app/org.mozilla.firefox/.mozilla/firefox"),
    ] {
        if let Ok(entries) = std::fs::read_dir(&firefox) {
            for entry in entries.flatten() {
                if entry.path().join("cert9.db").is_file() {
                    dbs.push(entry.path());
                }
            }
        }
    }
    dbs
}

#[cfg(not(windows))]
fn nss_certutil() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join("certutil"))
        .find(|p| p.is_file())
}

#[cfg(not(windows))]
fn in_db(certutil: &Path, db: &Path) -> bool {
    Command::new(certutil)
        .arg("-d")
        .arg(format!("sql:{}", db.display()))
        .args(["-L", "-n", NSS_NICK])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[cfg(not(windows))]
pub fn trusted(_ca: &Ca) -> Option<bool> {
    let certutil = nss_certutil()?;
    let dbs: Vec<_> = nss_dbs().into_iter().filter(|d| d.is_dir()).collect();
    if dbs.is_empty() {
        return None;
    }
    Some(dbs.iter().all(|db| in_db(&certutil, db)))
}

#[cfg(not(windows))]
fn system_hint(ca: &Ca) -> String {
    format!(
        "para curl y el resto del sistema (pide sudo): Debian/Ubuntu: sudo cp {c} /usr/local/share/ca-certificates/hostig-ca.crt && sudo update-ca-certificates; Fedora: sudo trust anchor {c}",
        c = ca.cert.display()
    )
}

#[cfg(not(windows))]
pub fn trust(ca: &Ca) -> Outcome {
    let Some(certutil) = nss_certutil() else {
        return Outcome {
            ok: false,
            detail: json!({
                "message": "falta certutil de NSS",
                "cause": "Chrome y Firefox guardan sus certificados en bases NSS y hace falta certutil para añadir la CA",
                "action": "instala libnss3-tools (Debian/Ubuntu) o nss-tools (Fedora) y vuelve a confiar",
                "system": system_hint(ca),
            }),
        };
    };
    let mut done = Vec::new();
    let mut failed = Vec::new();
    for db in nss_dbs() {
        if !db.exists() {
            // La base de Chrome puede no existir aún: se crea vacía.
            if std::fs::create_dir_all(&db).is_err() {
                continue;
            }
            let _ = Command::new(&certutil)
                .arg("-d")
                .arg(format!("sql:{}", db.display()))
                .args(["-N", "--empty-password"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        let ok = Command::new(&certutil)
            .arg("-d")
            .arg(format!("sql:{}", db.display()))
            .args(["-A", "-t", "C,,", "-n", NSS_NICK, "-i"])
            .arg(&ca.cert)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok {
            done.push(db.display().to_string());
        } else {
            failed.push(db.display().to_string());
        }
    }
    Outcome {
        ok: failed.is_empty() && !done.is_empty(),
        detail: json!({
            "nss": done,
            "failed": failed,
            "note": "cierra y abre el navegador para que lo vea",
            "system": system_hint(ca),
        }),
    }
}

#[cfg(not(windows))]
pub fn untrust(_ca: &Ca) -> Outcome {
    let Some(certutil) = nss_certutil() else {
        return Outcome {
            ok: true,
            detail: json!({ "already": "sin certutil no pudo haberse instalado desde Hostig" }),
        };
    };
    let mut removed = Vec::new();
    for db in nss_dbs() {
        if db.is_dir() && in_db(&certutil, &db) {
            let ok = Command::new(&certutil)
                .arg("-d")
                .arg(format!("sql:{}", db.display()))
                .args(["-D", "-n", NSS_NICK])
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if ok {
                removed.push(db.display().to_string());
            }
        }
    }
    Outcome {
        ok: true,
        detail: json!({ "removed": removed }),
    }
}

pub fn status_json(ca: &Ca, https_port: Option<u64>) -> Value {
    json!({
        "ca": ca.cert.display().to_string(),
        "sha1": ca.sha1,
        "sha256": ca.sha256,
        "trusted": trusted(ca),
        "https_port": https_port,
    })
}
