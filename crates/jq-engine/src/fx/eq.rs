//! The equalizer: up to [`MAX_BANDS`] bands in a row, each of up to [`STAGES`] filters.

use crate::bus::Frame;
use crate::filter::{Coefs, Filter, STAGES};

use super::settings::{BandShape, MAX_BANDS, Values};

pub(super) struct Eq {
    bands: [[Filter; STAGES]; MAX_BANDS],
    rate: f64,
}

impl Eq {
    pub(super) fn new(rate: f32) -> Self {
        Self { bands: [[Filter::OFF; STAGES]; MAX_BANDS], rate: f64::from(rate) }
    }

    pub(super) fn aim(&mut self, values: &Values, shapes: &[Option<BandShape>; MAX_BANDS], frames: u32) {
        let bands = values.as_chunks::<3>().0.iter().zip(shapes);
        for (filters, (values, &shape)) in self.bands.iter_mut().zip(bands) {
            let [freq, gain_db, q] = values.map(f64::from);
            let to = shape.map_or([Coefs::FLAT; STAGES], |shape| {
                Coefs::band(shape, freq.exp2(), gain_db, q.exp2(), self.rate)
            });
            filters.iter_mut().zip(to).for_each(|(filter, to)| filter.aim(shape, to, frames));
        }
    }

    pub(super) fn run(&mut self, frames: &mut [Frame]) {
        self.filters().for_each(|filter| filter.run(frames));
    }

    pub(super) fn clear(&mut self) {
        self.filters().for_each(Filter::clear);
    }

    /// Lowers what it still holds to `level` of that.
    pub(super) fn lower(&mut self, level: f32) {
        self.filters().for_each(|filter| filter.lower(level));
    }

    fn filters(&mut self) -> impl Iterator<Item = &mut Filter> {
        self.bands.as_flattened_mut().iter_mut()
    }

    /// One swing of the lowest frequency: ringing longer than that is heard on the way.
    pub(super) fn memory(&self) -> u32 {
        if self.bands.as_flattened().iter().all(Filter::is_flat) { 0 } else { (self.rate / 20.0) as u32 }
    }
}
