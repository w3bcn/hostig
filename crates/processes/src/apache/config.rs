//! Generación de httpd.conf, health y vhost de prueba (ADR 0005).

use std::fs;
use std::path::{Path, PathBuf};

use crate::error::{ProcessError, Result};
use crate::projects::Project;

pub const DEFAULT_APACHE_ID: &str = "apache-default";

const HTTPD_TEMPLATE: &str = include_str!("../../../../templates/apache/httpd.conf.template");
const HEALTH_TEMPLATE: &str = include_str!("../../../../templates/apache/health.php.template");
const INDEX_TEMPLATE: &str = include_str!("../../../../templates/apache/index.php.template");

#[derive(Debug, Clone)]
pub struct ApachePaths {
    pub id: String,
    pub root: PathBuf,
    pub httpd_conf: PathBuf,
    pub error_log: PathBuf,
    pub access_log: PathBuf,
    pub pid_file: PathBuf,
    pub document_root: PathBuf,
    pub hostig_dir: PathBuf,
    pub health_php: PathBuf,
}

impl ApachePaths {
    pub fn new(data_dir: &Path, id: &str) -> Self {
        let root = data_dir.join("apache").join(id);
        let hostig_dir = root.join("hostig");
        Self {
            id: id.to_string(),
            httpd_conf: root.join("httpd.conf"),
            error_log: root.join("logs").join("error.log"),
            access_log: root.join("logs").join("access.log"),
            pid_file: root.join("httpd.pid"),
            document_root: data_dir.join("www").join("default"),
            hostig_dir: hostig_dir.clone(),
            health_php: hostig_dir.join("health.php"),
            root,
        }
    }

    pub fn ensure_dirs(&self) -> Result<()> {
        fs::create_dir_all(self.root.join("logs"))?;
        fs::create_dir_all(self.root.join("run"))?;
        fs::create_dir_all(&self.document_root)?;
        fs::create_dir_all(&self.hostig_dir)?;
        Ok(())
    }
}

/// Localiza ServerRoot (carpeta con `bin/httpd` y `modules/`).
pub fn find_server_root(runtime_root: &Path) -> Result<PathBuf> {
    if httpd_in(&runtime_root.join("bin")).is_some() {
        return Ok(runtime_root.to_path_buf());
    }
    if let Ok(entries) = fs::read_dir(runtime_root) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() && httpd_in(&path.join("bin")).is_some() {
                return Ok(path);
            }
        }
    }
    Err(ProcessError::new(
        "binarios Apache no encontrados",
        format!("no hay httpd bajo {}", runtime_root.display()),
        "instala apache del catálogo con hostig runtimes install",
    ))
}

pub fn httpd_in(bin: &Path) -> Option<PathBuf> {
    let with_exe = bin.join("httpd.exe");
    if with_exe.is_file() {
        return Some(with_exe);
    }
    let plain = bin.join("httpd");
    if plain.is_file() {
        return Some(plain);
    }
    None
}

/// En Linux y macOS: `mod_unixd` (en Windows no existe), el directorio de
/// ejecución (mutex, sockets) dentro de la carpeta de Apache (el build
/// reubicable no trae `logs/` y no se escribe en el runtime) y el MPM event con
/// un solo proceso hijo. Con varios hijos cada uno tendría su propio estado del
/// balanceador y, mientras un php-cgi se recicla, otro hijo podría dar 503.
/// En Windows el texto no cambia.
#[cfg(unix)]
fn unix_additions(paths: &ApachePaths, conf: String) -> String {
    let run = path_conf(&paths.root.join("run"));
    let block = format!(
        "LoadModule unixd_module modules/mod_unixd.so\n\
         DefaultRuntimeDir \"{run}\"\n\
         Mutex \"file:{run}\" default\n\
         # Un solo proceso hijo con hilos, como mpm_winnt en Windows: el estado del\n\
         # balanceador (miembro php-cgi reciclándose) lo comparten todas las peticiones.\n\
         StartServers 1\n\
         ServerLimit 1\n\
         ThreadsPerChild 64\n\
         MaxRequestWorkers 64\n\
         MinSpareThreads 16\n\
         MaxSpareThreads 64\n\n\
         TypesConfig "
    );
    conf.replacen("TypesConfig ", &block, 1)
}

#[cfg(not(unix))]
fn unix_additions(_paths: &ApachePaths, conf: String) -> String {
    conf
}

/// HTTPS: puerto y certificado de los sitios (servidor + CA) con su clave.
#[derive(Debug, Clone)]
pub struct HttpsParams {
    pub port: u16,
    pub cert: PathBuf,
    pub key: PathBuf,
}

pub struct HealthDbParams<'a> {
    pub host: &'a str,
    pub port: u16,
    pub user: &'a str,
    pub password: &'a str,
}

/// Regenera conf, health.php e index.php de bienvenida.
///
/// PHP: `<FilesMatch "(?i)\.php$">` + `SetHandler proxy:balancer://php/` y
/// `ProxyFCGIBackendType GENERIC` (sin router ni ProxyPassMatch). En Windows,
/// `ProxyFCGISetEnvIf` quita la barra de `SCRIPT_FILENAME`/`PATH_TRANSLATED`
/// cuando llegan como `/C:/...` (php-cgi). No hay `RewriteRule` de Hostig ni
/// `HOSTIG_SCRIPT`: los `.htaccess` del usuario se comportan como en Apache.
/// `.php` con punto/espacio final se deniega con `FilesMatch`/`LocationMatch`
/// a nivel de servidor. El health usa `Alias` fuera del DocumentRoot.
pub fn regenerate_apache_config(
    paths: &ApachePaths,
    server_root: &Path,
    http_port: u16,
    php_ports: &[u16],
    db: &HealthDbParams<'_>,
    projects: &[Project],
    https: Option<&HttpsParams>,
) -> Result<()> {
    paths.ensure_dirs()?;
    let members = php_ports
        .iter()
        .map(|p| {
            // Sin barra final: con "/" Apache arma fcgi://host:port//C:/... en Windows.
            // disablereuse: evita reutilizar un socket FastCGI tras el reciclado de php-cgi.
            // retry=0: un miembro que se está reciclando no queda fuera un segundo
            // entero; con OPcache las peticiones van rápidas y en ese segundo el
            // otro miembro también podía reciclarse (503 con todos en error).
            format!("    BalancerMember fcgi://127.0.0.1:{p} retry=0 disablereuse=On")
        })
        .collect::<Vec<_>>()
        .join("\n");
    let conf = HTTPD_TEMPLATE
        .replace("{{SERVER_ROOT}}", &path_conf(server_root))
        .replace("{{HTTP_PORT}}", &http_port.to_string())
        .replace("{{PID_FILE}}", &path_conf(&paths.pid_file))
        .replace("{{ERROR_LOG}}", &path_conf(&paths.error_log))
        .replace("{{ACCESS_LOG}}", &path_conf(&paths.access_log))
        .replace("{{DOCUMENT_ROOT}}", &path_conf(&paths.document_root))
        .replace("{{HOSTIG_DIR}}", &path_conf(&paths.hostig_dir))
        .replace("{{HEALTH_PHP}}", &path_conf(&paths.health_php))
        .replace("{{BALANCER_MEMBERS}}", &members)
        .replace(
            "{{PROJECT_VHOSTS}}",
            &project_vhosts(http_port, projects, None),
        )
        .replace(
            "{{HTTPS}}",
            &https
                .map(|h| https_block(h, &paths.document_root, projects))
                .unwrap_or_default(),
        );
    let conf = unix_additions(paths, conf);
    fs::write(&paths.httpd_conf, conf.as_bytes())?;

    let health = HEALTH_TEMPLATE
        .replace("{{DB_HOST}}", db.host)
        .replace("{{DB_PORT}}", &db.port.to_string())
        .replace("{{DB_USER}}", &escape_php_single(db.user))
        .replace("{{DB_PASSWORD}}", &escape_php_single(db.password));
    fs::write(&paths.health_php, health.as_bytes())?;
    // El health embebe la contraseña de hostig_health: solo el usuario.
    hostig_ipc::restrict_to_user_and_system(&paths.health_php).map_err(|error| {
        ProcessError::new(
            "no se pudieron fijar permisos de health.php",
            error.to_string(),
            "revisa la ACL del usuario actual",
        )
    })?;

    // Eliminar router legado si quedó de una versión anterior.
    let legacy_router = paths.hostig_dir.join("fcgi-router.php");
    if legacy_router.is_file() {
        let _ = fs::remove_file(&legacy_router);
    }

    let index_path = paths.document_root.join("index.php");
    if !index_path.is_file() {
        fs::write(&index_path, INDEX_TEMPLATE.as_bytes())?;
    }
    Ok(())
}

/// Un VirtualHost por proyecto: `<nombre>.localhost` y sus subdominios
/// (`www.<nombre>.localhost`). Mismas reglas de PHP que el sitio por defecto; el
/// sitio por defecto sigue siendo el primero (el que atiende cualquier otro Host).
fn project_vhosts(port: u16, projects: &[Project], https: Option<&HttpsParams>) -> String {
    projects
        .iter()
        .map(|p| vhost(port, Some(&p.host()), &p.document_root, https))
        .collect::<Vec<_>>()
        .join("\n")
}

fn vhost(port: u16, host: Option<&str>, root: &Path, https: Option<&HttpsParams>) -> String {
    let root = path_conf(root);
    let mut out = format!("<VirtualHost 127.0.0.1:{port}>\n");
    if let Some(host) = host {
        out.push_str(&format!(
            "    ServerName {host}\n    ServerAlias *.{host}\n"
        ));
    } else {
        out.push_str("    ServerName localhost\n");
    }
    if let Some(https) = https {
        out.push_str(&format!(
            "    SSLEngine on\n    SSLCertificateFile \"{}\"\n    SSLCertificateKeyFile \"{}\"\n",
            path_conf(&https.cert),
            path_conf(&https.key)
        ));
    }
    out.push_str(&format!(
        "    DocumentRoot \"{root}\"\n\
         \x20   ProxyFCGIBackendType GENERIC\n\
         \x20   ProxyFCGISetEnvIf \"reqenv('SCRIPT_FILENAME') =~ m#^/+([a-zA-Z]:/.*)$#\" SCRIPT_FILENAME \"$1\"\n\
         \x20   ProxyFCGISetEnvIf \"reqenv('PATH_TRANSLATED') =~ m#^/+([a-zA-Z]:/.*)$#\" PATH_TRANSLATED \"$1\"\n\
         \x20   <Directory \"{root}\">\n\
         \x20       Options Indexes FollowSymLinks\n\
         \x20       AllowOverride All\n\
         \x20       Require all granted\n\
         \x20       DirectoryIndex index.php index.html\n\
         \x20       <FilesMatch \"(?i)\\.php$\">\n\
         \x20           <If \"-f %{{REQUEST_FILENAME}}\">\n\
         \x20               SetHandler \"proxy:balancer://php/\"\n\
         \x20           </If>\n\
         \x20       </FilesMatch>\n\
         \x20   </Directory>\n\
         </VirtualHost>\n"
    ));
    out
}

/// mod_ssl, el puerto HTTPS y los mismos sitios que en HTTP. El certificado de
/// los sitios lleva todos los nombres (SAN), así que vale para cualquier vhost.
fn https_block(https: &HttpsParams, default_root: &Path, projects: &[Project]) -> String {
    let mut out = format!(
        "LoadModule ssl_module modules/mod_ssl.so\n\
         Listen 127.0.0.1:{port}\n\
         SSLProtocol -all +TLSv1.2 +TLSv1.3\n\
         SSLSessionCache none\n\
         SSLHonorCipherOrder off\n\n",
        port = https.port
    );
    out.push_str(&vhost(https.port, None, default_root, Some(https)));
    out.push('\n');
    out.push_str(&project_vhosts(https.port, projects, Some(https)));
    out
}

fn path_conf(path: &Path) -> String {
    path.display().to_string().replace('\\', "/")
}

fn escape_php_single(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\'', "\\'")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn genera_balancer_filesmatch_y_health_sin_router() {
        let dir = tempfile::tempdir().unwrap();
        let paths = ApachePaths::new(dir.path(), DEFAULT_APACHE_ID);
        let server = dir.path().join("Apache24");
        fs::create_dir_all(server.join("bin")).unwrap();
        regenerate_apache_config(
            &paths,
            &server,
            8080,
            &[9000, 9001],
            &HealthDbParams {
                host: "127.0.0.1",
                port: 3306,
                user: "hostig_health",
                password: "sec'ret",
            },
            &[],
            None,
        )
        .unwrap();
        let conf = fs::read_to_string(&paths.httpd_conf).unwrap();
        assert!(
            conf.contains("BalancerMember fcgi://127.0.0.1:9000 ")
                && conf.contains("retry=0")
                && conf.contains("disablereuse=On"),
            "{conf}"
        );
        assert!(conf.contains("SetHandler \"proxy:balancer://php/\""));
        assert!(conf.contains("FilesMatch \"(?i)\\.php$\""));
        assert!(conf.contains("ProxyFCGIBackendType GENERIC"));
        assert!(conf.contains("FilesMatch \"(?i)\\.php[\\. ]+$\""));
        assert!(conf.contains("LocationMatch \"(?i)\\.php(\\.|%20| )(/|$)\""));
        assert!(conf.contains("SCRIPT_FILENAME \"$1\""));
        assert!(conf.contains("PATH_TRANSLATED \"$1\""));
        assert!(conf.contains("^/+([a-zA-Z]:/.*)$"));
        assert!(!conf.contains("HOSTIG_SCRIPT"));
        assert!(!conf.contains("InheritDownBefore"));
        assert!(!conf.contains("ProxyPassMatch \""));
        assert!(!conf.contains("AddType application/x-httpd-php"));
        assert!(!conf.contains("fcgi-router"));
        assert!(conf.contains("Alias /__hostig/health"));
        assert!(conf.contains("Listen 127.0.0.1:8080"));
        assert!(!conf.contains("{{"));
        let health = fs::read_to_string(&paths.health_php).unwrap();
        assert!(health.contains("sec\\'ret"));
        assert!(health.contains("hostig_health"));
        assert!(paths.document_root.join("index.php").is_file());
        assert!(!paths.hostig_dir.join("fcgi-router.php").is_file());
    }

    #[test]
    fn un_virtualhost_por_proyecto() {
        let dir = tempfile::tempdir().unwrap();
        let paths = ApachePaths::new(dir.path(), DEFAULT_APACHE_ID);
        let server = dir.path().join("Apache24");
        fs::create_dir_all(server.join("bin")).unwrap();
        crate::projects::create(dir.path(), "blog").unwrap();
        let tienda = dir.path().join("www").join("tienda").join("public");
        fs::create_dir_all(&tienda).unwrap();
        fs::write(tienda.join("index.php"), "<?php").unwrap();
        let projects = crate::projects::list(dir.path());
        regenerate_apache_config(
            &paths,
            &server,
            8080,
            &[9000],
            &HealthDbParams {
                host: "127.0.0.1",
                port: 3306,
                user: "hostig_health",
                password: "x",
            },
            &projects,
            Some(&HttpsParams {
                port: 8443,
                cert: dir.path().join("ca").join("sitios.crt"),
                key: dir.path().join("ca").join("sitios.key"),
            }),
        )
        .unwrap();
        let conf = fs::read_to_string(&paths.httpd_conf).unwrap();
        assert!(conf.contains("ServerName blog.localhost"), "{conf}");
        assert!(conf.contains("ServerAlias *.blog.localhost"));
        assert!(conf.contains("ServerName tienda.localhost"));
        assert!(conf.contains("/www/tienda/public\""), "{conf}");
        assert_eq!(conf.matches("<VirtualHost 127.0.0.1:8080>").count(), 3);
        // El sitio por defecto va primero: atiende cualquier otro Host.
        let default_at = conf.find("<VirtualHost").unwrap();
        assert!(conf[default_at..].find("ServerName blog").unwrap() > 0);
        assert!(!conf[..default_at].contains("ServerName blog"));
        assert!(conf.contains("FilesMatch \"(?i)\\.php$\""));
        assert!(!conf.contains("{{"));
        // HTTPS: mod_ssl, su puerto y los mismos sitios con SSLEngine.
        assert!(conf.contains("LoadModule ssl_module modules/mod_ssl.so"));
        assert!(conf.contains("Listen 127.0.0.1:8443"));
        assert_eq!(conf.matches("<VirtualHost 127.0.0.1:8443>").count(), 3);
        assert_eq!(conf.matches("SSLEngine on").count(), 3);
        assert!(conf.contains("/ca/sitios.crt\""));
    }
}
