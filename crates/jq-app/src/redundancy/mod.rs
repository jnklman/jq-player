//! Two computers with the same show, as the operator sees them: the indicator in the header and its popover ([`status`]),
//! what has to be decided ([`matter`]), the messages that may not have been sent ([`unsent`]), and the words for all of
//! it ([`texts`]). What is set up is a tab of the settings (`dialogs/settings/redundancy_tab.rs`). The backend decides
//! everything; its state comes with the runtime state, also while no show is open.

mod matter;
mod status;
pub mod texts;
mod unsent;

pub use matter::{Asking, Matter, MatterDialog, ask};
pub use status::RedundancyStatus;

#[cfg(test)]
pub mod fixtures;
#[cfg(test)]
mod tests;
