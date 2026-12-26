//! What the UI knows of effects, wherever they are drawn: their names ([`crate::control::effect_label`]), their values
//! as fields show and set them ([`values`]), whole chains ([`chain`]) and the pictures of what each does
//! ([`eq_plot`], [`dynamics_plot`], [`time_plot`], [`drive_plot`], [`stereo_plot`]).

pub mod chain;
pub mod drive_plot;
pub mod dynamics_plot;
pub mod eq_plot;
pub mod stereo_plot;
pub mod tap;
pub mod time_plot;
pub mod values;
