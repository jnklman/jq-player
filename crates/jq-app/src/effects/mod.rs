//! What the UI knows of effects, wherever they are drawn: their names ([`crate::control::effect_label`]), their values
//! as fields show and set them ([`values`]), whole chains ([`chain`]) and the curve of an equalizer ([`eq_plot`]).

pub mod chain;
pub mod dynamics_plot;
pub mod eq_plot;
pub mod time_plot;
pub mod values;
