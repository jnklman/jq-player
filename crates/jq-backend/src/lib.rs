//! The show thread and everything it owns, independent of the frontend: the
//! session (open show, runner, devices), the request queue the UI and the web
//! remote send into, background writes and jobs, the cue libraries and the
//! remote server. A frontend starts it with [`backend::spawn`], sends
//! [`backend::Request`]s through a [`channel::Backend`] and receives what it
//! shows through its [`backend::EventSink`].

pub mod backend;
pub mod channel;
pub mod clean_media;
pub mod displays;
mod jobs;
mod keepalive;
pub mod language;
pub mod library;
mod media_lock;
mod midi_out;
mod midi_port;
mod new_show;
mod random;
pub mod recent;
pub mod redundancy;
pub mod remote;
pub mod save_as;
pub mod session;
pub mod startup;
#[cfg(test)]
mod testing;
pub mod writer;
