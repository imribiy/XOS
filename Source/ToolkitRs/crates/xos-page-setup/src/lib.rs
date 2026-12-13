use std::sync::Arc;

use xos_core::Page;

mod logic;
mod page;
pub mod playbook_update;

pub use page::SetupPage;

pub fn pages(check_updates: fn() -> Result<&'static str, String>) -> Vec<Arc<dyn Page>> {
    vec![Arc::new(SetupPage::with_update_check(check_updates))]
}
