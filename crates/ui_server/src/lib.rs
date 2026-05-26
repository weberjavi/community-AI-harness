//! Local HTTP UI boundary.

pub fn ui_server_ready() -> bool {
    harness_domain::domain_ready() && harness_local_store::local_store_ready()
}
