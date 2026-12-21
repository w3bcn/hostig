//! HTTPS local (fase 2): una CA por usuario y un certificado para los sitios.
//!
//! - La CA vive en `{datos}/ca/` y su clave no sale de ahí (solo legible por el
//!   usuario). Lleva *name constraints*: solo puede firmar `localhost`,
//!   `*.localhost`, `127.0.0.1` y `::1`. Aunque alguien se llevara la clave, no
//!   serviría para suplantar ningún sitio de internet.
//! - El certificado del servidor cubre `localhost`, `127.0.0.1`, `::1` y, por
//!   proyecto, `<nombre>.localhost` y `*.<nombre>.localhost`. Se regenera cuando
//!   cambian los proyectos o le quedan menos de 30 días.
//! - Confiar en la CA es decisión de la persona (ventana o CLI). Mientras no
//!   esté confiada, el navegador avisa; Hostig no instala nada por su cuenta.

use std::fs;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};

use rcgen::{
    BasicConstraints, CertificateParams, CidrSubnet, DistinguishedName, DnType,
    ExtendedKeyUsagePurpose, GeneralSubtree, IsCa, KeyPair, KeyUsagePurpose, NameConstraints,
    SanType,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use time::{Duration, OffsetDateTime};

use crate::error::{ProcessError, Result};

const CA_DAYS: i64 = 3650;
const LEAF_DAYS: i64 = 397;
const RENEW_BEFORE_DAYS: i64 = 30;

#[derive(Debug, Clone)]
pub struct TlsPaths {
    pub dir: PathBuf,
    pub ca_cert: PathBuf,
    pub ca_key: PathBuf,
    pub site_cert: PathBuf,
    pub site_key: PathBuf,
    /// Nombres y caducidad del certificado vigente (para saber si regenerar).
    pub site_meta: PathBuf,
}

impl TlsPaths {
    pub fn new(data_dir: &Path) -> Self {
        let dir = data_dir.join("ca");
        Self {
            ca_cert: dir.join("hostig-ca.crt"),
            ca_key: dir.join("hostig-ca.key"),
            site_cert: dir.join("sitios.crt"),
            site_key: dir.join("sitios.key"),
            site_meta: dir.join("sitios.meta"),
            dir,
        }
    }
}

/// Lo que la ventana y la CLI enseñan sobre la CA.
#[derive(Debug, Clone, Serialize)]
pub struct CaInfo {
    /// Ruta del certificado de la CA (lo que se confía).
    pub cert: String,
    /// SHA-1 en hexadecimal: la huella con la que Windows identifica el certificado.
    pub sha1: String,
    /// SHA-256 en hexadecimal, para comprobarla a mano.
    pub sha256: String,
}

fn tls_error(what: &str, error: impl std::fmt::Display) -> ProcessError {
    ProcessError::new(
        format!("no se pudo preparar el HTTPS local ({what})"),
        error.to_string(),
        "revisa la carpeta ca de los datos de Hostig; si está corrupta, bórrala y arranca de nuevo",
    )
}

fn write_private(path: &Path, text: &str) -> Result<()> {
    fs::write(path, text.as_bytes())?;
    hostig_ipc::restrict_to_user_and_system(path).map_err(|e| tls_error("permisos de la clave", e))
}

/// Crea la CA si no existe y devuelve sus datos.
pub fn ensure_ca(data_dir: &Path) -> Result<CaInfo> {
    let paths = TlsPaths::new(data_dir);
    if !(paths.ca_cert.is_file() && paths.ca_key.is_file()) {
        fs::create_dir_all(&paths.dir)?;
        let key = KeyPair::generate().map_err(|e| tls_error("clave de la CA", e))?;
        let mut params = CertificateParams::default();
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, ca_common_name());
        dn.push(DnType::OrganizationName, "Hostig (local)");
        params.distinguished_name = dn;
        params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        params.key_usages = vec![
            KeyUsagePurpose::KeyCertSign,
            KeyUsagePurpose::CrlSign,
            KeyUsagePurpose::DigitalSignature,
        ];
        params.name_constraints = Some(NameConstraints {
            permitted_subtrees: vec![
                GeneralSubtree::DnsName("localhost".into()),
                GeneralSubtree::IpAddress(CidrSubnet::from_v4_prefix([127, 0, 0, 1], 32)),
                GeneralSubtree::IpAddress(CidrSubnet::from_v6_prefix(
                    Ipv6Addr::LOCALHOST.octets(),
                    128,
                )),
            ],
            excluded_subtrees: vec![],
        });
        let now = OffsetDateTime::now_utc();
        params.not_before = now - Duration::days(1);
        params.not_after = now + Duration::days(CA_DAYS);
        let cert = params
            .self_signed(&key)
            .map_err(|e| tls_error("firma de la CA", e))?;
        write_private(&paths.ca_key, &key.serialize_pem())?;
        fs::write(&paths.ca_cert, cert.pem())?;
        // Una CA nueva invalida el certificado de los sitios.
        let _ = fs::remove_file(&paths.site_meta);
    }
    ca_info(data_dir)
}

/// Un CN que distinga esta CA de la de otra persona o máquina en el almacén.
fn ca_common_name() -> String {
    let user = std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_else(|_| "usuario".into());
    let host = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_default();
    if host.is_empty() {
        format!("Hostig CA local ({user})")
    } else {
        format!("Hostig CA local ({user}@{host})")
    }
}

pub fn ca_info(data_dir: &Path) -> Result<CaInfo> {
    let paths = TlsPaths::new(data_dir);
    let pem = fs::read_to_string(&paths.ca_cert)?;
    let der = pem_to_der(&pem).ok_or_else(|| tls_error("certificado de la CA", "PEM ilegible"))?;
    Ok(CaInfo {
        cert: paths.ca_cert.display().to_string(),
        sha1: sha1_hex(&der),
        sha256: hex::encode(Sha256::digest(&der)),
    })
}

fn pem_to_der(pem: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    let body: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
    base64::engine::general_purpose::STANDARD
        .decode(body.trim())
        .ok()
}

/// Huella SHA-1: la que Windows usa para identificar un certificado en su
/// almacén (no se usa para nada de seguridad).
fn sha1_hex(data: &[u8]) -> String {
    use sha1::Digest as _;
    hex::encode(sha1::Sha1::digest(data))
}

/// Nombres que cubre el certificado de los sitios.
pub fn site_names(projects: &[String]) -> Vec<String> {
    let mut names = vec!["localhost".to_string()];
    for p in projects {
        names.push(format!("{p}.localhost"));
        names.push(format!("*.{p}.localhost"));
    }
    names
}

/// Asegura el certificado de los sitios para estos proyectos. Devuelve las rutas
/// del certificado y la clave.
pub fn ensure_site_cert(data_dir: &Path, projects: &[String]) -> Result<(PathBuf, PathBuf)> {
    ensure_ca(data_dir)?;
    let paths = TlsPaths::new(data_dir);
    let names = site_names(projects);
    let wanted_meta = names.join(",");
    let now = OffsetDateTime::now_utc();
    if let Ok(meta) = fs::read_to_string(&paths.site_meta) {
        if let Some((list, expiry)) = meta.trim().rsplit_once('|') {
            let fresh = expiry
                .parse::<i64>()
                .map(|t| t - now.unix_timestamp() > RENEW_BEFORE_DAYS * 86_400)
                .unwrap_or(false);
            if list == wanted_meta && fresh && paths.site_cert.is_file() && paths.site_key.is_file()
            {
                return Ok((paths.site_cert, paths.site_key));
            }
        }
    }

    let ca_key_pem = fs::read_to_string(&paths.ca_key)?;
    let ca_key = KeyPair::from_pem(&ca_key_pem).map_err(|e| tls_error("clave de la CA", e))?;
    let ca_pem = fs::read_to_string(&paths.ca_cert)?;
    let ca_params = CertificateParams::from_ca_cert_pem(&ca_pem).map_err(|e| tls_error("CA", e))?;
    let ca = ca_params
        .self_signed(&ca_key)
        .map_err(|e| tls_error("CA", e))?;

    let key = KeyPair::generate().map_err(|e| tls_error("clave del servidor", e))?;
    let mut params = CertificateParams::default();
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, "localhost");
    dn.push(DnType::OrganizationName, "Hostig (local)");
    params.distinguished_name = dn;
    let mut sans = Vec::new();
    for name in &names {
        sans.push(SanType::DnsName(
            name.clone()
                .try_into()
                .map_err(|e| tls_error("nombre del certificado", e))?,
        ));
    }
    sans.push(SanType::IpAddress(IpAddr::V4(Ipv4Addr::LOCALHOST)));
    sans.push(SanType::IpAddress(IpAddr::V6(Ipv6Addr::LOCALHOST)));
    params.subject_alt_names = sans;
    params.is_ca = IsCa::ExplicitNoCa;
    // Clave ECDSA: solo firma (keyEncipherment es de RSA).
    params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    params.not_before = now - Duration::days(1);
    let not_after = now + Duration::days(LEAF_DAYS);
    params.not_after = not_after;
    let cert = params
        .signed_by(&key, &ca, &ca_key)
        .map_err(|e| tls_error("firma del certificado", e))?;
    write_private(&paths.site_key, &key.serialize_pem())?;
    // Certificado del servidor y, detrás, el de la CA (cadena completa).
    fs::write(&paths.site_cert, format!("{}{}", cert.pem(), ca_pem))?;
    fs::write(
        &paths.site_meta,
        format!("{wanted_meta}|{}", not_after.unix_timestamp()),
    )?;
    Ok((paths.site_cert, paths.site_key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha1_conocido() {
        assert_eq!(sha1_hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(sha1_hex(b""), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
    }

    #[test]
    fn ca_y_certificado_de_sitios() {
        let dir = tempfile::tempdir().unwrap();
        let ca = ensure_ca(dir.path()).unwrap();
        assert_eq!(ca.sha1.len(), 40);
        // La CA no cambia entre llamadas.
        assert_eq!(ensure_ca(dir.path()).unwrap().sha256, ca.sha256);

        let (cert, key) = ensure_site_cert(dir.path(), &["blog".into()]).unwrap();
        let first = fs::read_to_string(&cert).unwrap();
        assert!(
            first.matches("BEGIN CERTIFICATE").count() == 2,
            "servidor + CA"
        );
        assert!(fs::read_to_string(&key).unwrap().contains("PRIVATE KEY"));

        // Mismos proyectos: no se regenera.
        ensure_site_cert(dir.path(), &["blog".into()]).unwrap();
        assert_eq!(fs::read_to_string(&cert).unwrap(), first);
        // Otro proyecto: certificado nuevo.
        ensure_site_cert(dir.path(), &["blog".into(), "tienda".into()]).unwrap();
        assert_ne!(fs::read_to_string(&cert).unwrap(), first);
        assert!(fs::read_to_string(TlsPaths::new(dir.path()).site_meta)
            .unwrap()
            .contains("*.tienda.localhost"));
    }

    #[test]
    fn nombres_del_certificado() {
        assert_eq!(
            site_names(&["blog".into()]),
            ["localhost", "blog.localhost", "*.blog.localhost"]
        );
    }
}
