//! Local-only persistence boundary.

pub fn local_store_ready() -> bool {
    harness_domain::AppSettings::default().validate().is_ok()
}
