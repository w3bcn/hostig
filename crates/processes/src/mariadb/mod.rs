//! Instancia MariaDB: config, init, start/stop, preflight y protecciones (3a+3b).

mod config;
mod health_user;
mod init;
mod logparse;
mod preflight;
mod project_db;
mod quarantine;
mod service;
mod settings;

pub use config::{
    generate_my_ini, read_password, regenerate_my_ini, ConfigRegen, InstancePaths,
    DEFAULT_INSTANCE_ID, DEFAULT_PORT,
};
pub use health_user::{ensure_health_user, HEALTH_USER};
pub use init::ensure_initialized;
pub use logparse::{
    last_nonempty_line, log_contains_crash_recovery, log_contains_fatal_innodb, log_contains_ready,
    log_contains_shutdown, new_log_offset, read_log_since,
};
pub use preflight::{run_preflight, PreflightIssue, PreflightOutcome};
pub use project_db::{ensure_project_db, load_project_db, project_db_file, ProjectDb};
pub use quarantine::{
    list_quarantines, quarantine_detected, restore_quarantine, QuarantineManifest,
};
pub use service::{
    DbJobStatus, DbService, DbState, DbStatus, StartRequest, StopOptions, DEFAULT_MARIADB_VERSION,
    TEST_DB_PROBE_ENV, TEST_MARIADBD_ENV,
};
pub use settings::{GlobalManifest, MariadbSettings};
