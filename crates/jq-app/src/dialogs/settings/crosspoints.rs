//! Rules of the routing matrix: which channels it shows and what is said of them, and how a crosspoint, a pair, mono or
//! nothing at all is written into the draft of the settings.

use std::collections::BTreeMap;

use jq_core::{BusSide, LocalSettings, Route};
use jq_show::SILENCE_DB;

use crate::audio_setup::{PreviewMode, bus_channels};
use crate::model::View;

/// The sides of a bus in the order of their lines.
pub const SIDES: [BusSide; 2] = [BusSide::Left, BusSide::Right];

/// The level of both sides of a bus laid onto one channel.
pub const MONO_DB: f64 = -6.0;

/// Most columns shown in a row; channels used beyond have a column each.
const MOST: usize = 512;

/// The channels the matrix has a column for: as many as are set, else as the device offers, else as are used, at least
/// two; then those beyond that a bus of the show plays on.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Columns {
    /// Channels 1 to this one.
    whole: usize,
    beyond: Vec<usize>,
    limit: Option<u16>,
    /// The first channel of the preview's pair, where it plays on this device.
    preview: Option<usize>,
    /// The channel of the pilot tone.
    tone: Option<usize>,
    /// The channel timecode goes out on.
    timecode: Option<usize>,
}

impl Columns {
    /// `limit`: the channels that exist, `None` while unknown.
    pub fn new(draft: &LocalSettings, view: &View, limit: Option<u16>) -> Self {
        let preview =
            (PreviewMode::of(draft) == PreviewMode::Main).then(|| draft.preview_channel.unwrap_or(1));
        let mut used: Vec<usize> =
            view.show.busses.iter().flat_map(|bus| bus_channels(draft, &bus.id)).collect();
        used.sort_unstable();
        used.dedup();
        let whole = limit.map(usize::from).unwrap_or_else(|| {
            let preview = preview.map(|first| first.saturating_add(1));
            used.last().copied().max(preview).max(draft.tone_channel()).max(draft.ltc.channel).unwrap_or(0)
        });
        let whole = whole.clamp(2, MOST);
        used.retain(|channel| *channel > whole);
        Self { whole, beyond: used, limit, preview, tone: draft.tone_channel(), timecode: draft.ltc.channel }
    }

    pub fn count(&self) -> usize {
        self.whole + self.beyond.len()
    }

    /// The channel (from 1) of column `at` (from 0), which there is.
    pub fn channel(&self, at: usize) -> usize {
        if at < self.whole { at + 1 } else { self.beyond.get(at - self.whole).copied().unwrap_or(at + 1) }
    }

    /// How many channels exist; `None` while unknown.
    pub fn limit(&self) -> Option<u16> {
        self.limit
    }

    /// The device lacks the channel.
    pub fn lacks(&self, channel: usize) -> bool {
        self.limit.is_some_and(|limit| channel > usize::from(limit))
    }

    /// The preview plays on the channel.
    pub fn previews(&self, channel: usize) -> bool {
        self.preview.is_some_and(|first| channel == first || channel == first.saturating_add(1))
    }

    /// The pilot tone is on the channel, and no bus is heard there.
    pub fn has_tone(&self, channel: usize) -> bool {
        self.tone == Some(channel)
    }

    /// Timecode goes out on the channel, and no bus is heard there.
    pub fn has_timecode(&self, channel: usize) -> bool {
        self.timecode == Some(channel)
    }

    /// The channels shown that the device lacks.
    pub fn missing(&self) -> Vec<usize> {
        (0..self.count()).map(|at| self.channel(at)).filter(|channel| self.lacks(*channel)).collect()
    }

    /// The channels that exist, as far as the matrix has them.
    pub fn existing(&self) -> impl Iterator<Item = usize> + '_ {
        (1..=self.whole).filter(|channel| !self.lacks(*channel))
    }
}

/// The crosspoints that are heard, by side (left first) and channel; of one given twice the last counts, as in the
/// engine.
fn heard(routes: &[Route]) -> BTreeMap<(bool, usize), f64> {
    let mut heard: BTreeMap<_, _> =
        routes.iter().map(|route| ((route.side == BusSide::Right, route.channel), route.level_db)).collect();
    heard.retain(|_, db| *db > SILENCE_DB);
    heard
}

/// The level of a crosspoint, dB; `None` where it is off.
pub fn level(draft: &LocalSettings, bus: &str, side: BusSide, channel: usize) -> Option<f64> {
    let routes = draft.routes(bus).iter().rev();
    let route = routes.into_iter().find(|route| route.side == side && route.channel == channel)?;
    (!route.is_silent()).then_some(route.level_db)
}

/// Sets a crosspoint to `level` (dB), or off.
pub fn set_level(
    draft: &mut LocalSettings,
    initial: &LocalSettings,
    bus: &str,
    side: BusSide,
    channel: usize,
    level: Option<f64>,
) {
    let mut points = heard(draft.routes(bus));
    let at = (side == BusSide::Right, channel);
    match level.map(|db| db.min(Route::MAX_DB)).filter(|db| *db > SILENCE_DB) {
        Some(db) => points.insert(at, db),
        None => points.remove(&at),
    };
    let routes = points.into_iter().map(|((right, channel), db)| Route {
        side: if right { BusSide::Right } else { BusSide::Left },
        channel,
        level_db: db,
    });
    draft.output_routing.insert(bus.to_owned(), routes.collect());
    keep_if_same(draft, initial, bus);
}

/// Lays a bus onto the pair from channel `first` on, left and right at 0 dB, and nowhere else.
pub fn set_pair(draft: &mut LocalSettings, initial: &LocalSettings, bus: &str, first: usize) {
    draft.set_pair(bus, first);
    keep_if_same(draft, initial, bus);
}

/// Lays both sides of a bus onto one channel, and nowhere else.
pub fn set_mono(draft: &mut LocalSettings, initial: &LocalSettings, bus: &str, channel: usize) {
    let routes = SIDES.map(|side| Route { side, channel, level_db: MONO_DB });
    draft.output_routing.insert(bus.to_owned(), routes.to_vec());
    keep_if_same(draft, initial, bus);
}

/// Takes a bus off every channel.
pub fn clear(draft: &mut LocalSettings, initial: &LocalSettings, bus: &str) {
    draft.output_routing.insert(bus.to_owned(), Vec::new());
    keep_if_same(draft, initial, bus);
}

/// The channel both sides of a bus are laid onto as [`set_mono`] does it.
pub fn mono_of(draft: &LocalSettings, bus: &str) -> Option<usize> {
    let points = heard(draft.routes(bus));
    let (&(_, channel), _) = points.first_key_value()?;
    let mono = SIDES.map(|side| Route { side, channel, level_db: MONO_DB });
    (points == heard(&mono)).then_some(channel)
}

/// A bus routed as in `initial` again is written as it is there, so the settings do not count as changed.
fn keep_if_same(draft: &mut LocalSettings, initial: &LocalSettings, bus: &str) {
    if heard(draft.routes(bus)) != heard(initial.routes(bus)) {
        return;
    }
    match initial.output_routing.get(bus) {
        Some(routes) => draft.output_routing.insert(bus.to_owned(), routes.clone()),
        None => draft.output_routing.remove(bus),
    };
}

#[cfg(test)]
mod tests {
    use jq_show::Bus;

    use super::*;

    fn route(side: BusSide, channel: usize, db: f64) -> Route {
        Route { side, channel, level_db: db }
    }

    #[test]
    fn a_crosspoint_is_set_and_taken_off() {
        let initial = LocalSettings::default();
        let mut draft = initial.clone();
        assert_eq!(level(&draft, "main", BusSide::Left, 1), Some(0.0), "a new bus plays on 1/2");
        assert_eq!(level(&draft, "main", BusSide::Left, 2), None);
        set_level(&mut draft, &initial, "main", BusSide::Left, 2, Some(20.0));
        assert_eq!(level(&draft, "main", BusSide::Left, 2), Some(Route::MAX_DB));
        assert_eq!(level(&draft, "main", BusSide::Right, 2), Some(0.0), "the others stay");
        set_level(&mut draft, &initial, "main", BusSide::Left, 1, Some(SILENCE_DB));
        assert_eq!(level(&draft, "main", BusSide::Left, 1), None);
        assert_eq!(draft.routes("main").len(), 2, "nothing silent is kept");
        // As it was: nothing changed.
        set_level(&mut draft, &initial, "main", BusSide::Left, 2, None);
        assert_ne!(draft, initial);
        set_level(&mut draft, &initial, "main", BusSide::Left, 1, Some(0.0));
        assert_eq!(draft, initial);
    }

    #[test]
    fn a_bus_routed_back_is_written_as_before() {
        let mut initial = LocalSettings::default();
        let odd = vec![
            route(BusSide::Right, 4, 0.0),
            route(BusSide::Left, 3, -9.0),
            route(BusSide::Left, 9, SILENCE_DB),
            route(BusSide::Left, 3, 0.0),
        ];
        initial.output_routing.insert("main".into(), odd);
        assert_eq!(level(&initial, "main", BusSide::Left, 3), Some(0.0), "the last of two counts");
        let mut draft = initial.clone();
        clear(&mut draft, &initial, "main");
        assert!(draft.routes("main").is_empty());
        set_pair(&mut draft, &initial, "main", 3);
        assert_eq!(draft, initial);
        set_mono(&mut draft, &initial, "main", 5);
        assert_eq!((mono_of(&draft, "main"), draft.pair_of("main")), (Some(5), None));
        assert_eq!(mono_of(&initial, "main"), None);
        set_level(&mut draft, &initial, "main", BusSide::Right, 5, Some(-7.0));
        assert_eq!(mono_of(&draft, "main"), None);
    }

    #[test]
    fn the_columns_are_the_devices_channels_and_the_missing_ones_in_use() {
        let mut view = View::default();
        view.show.busses = vec![Bus::new("main", "Main")];
        let mut draft = LocalSettings::default();
        let channels = |columns: &Columns| -> Vec<usize> {
            (0..columns.count()).map(|at| columns.channel(at)).collect()
        };
        assert_eq!(channels(&Columns::new(&draft, &view, Some(4))), [1, 2, 3, 4]);
        assert_eq!(channels(&Columns::new(&draft, &view, Some(1))), [1, 2], "at least two");
        assert_eq!(channels(&Columns::new(&draft, &view, None)), [1, 2]);
        draft.output_routing.insert(
            "main".into(),
            vec![
                route(BusSide::Left, 9, 0.0),
                route(BusSide::Right, 7, 0.0),
                route(BusSide::Left, 5, -120.0),
            ],
        );
        // One the show does not have.
        draft.output_routing.insert("old".into(), Route::pair(20).to_vec());
        let columns = Columns::new(&draft, &view, Some(4));
        assert_eq!((channels(&columns), columns.missing()), (vec![1, 2, 3, 4, 7, 9], vec![7, 9]));
        assert_eq!(columns.existing().collect::<Vec<_>>(), [1, 2, 3, 4]);
        let unknown = Columns::new(&draft, &view, None);
        assert_eq!((unknown.count(), unknown.missing()), (9, vec![]));
        // The preview's pair, on this device only.
        draft.preview_channel = Some(3);
        let columns = Columns::new(&draft, &view, Some(4));
        assert_eq!([2, 3, 4, 5].map(|channel| columns.previews(channel)), [false, true, true, false]);
        draft.preview_device = Some("phones".into());
        assert!(!Columns::new(&draft, &view, Some(4)).previews(3));
        // A channel out of all reason, from a file edited by hand.
        draft.output_routing.insert("main".into(), vec![route(BusSide::Left, usize::MAX, 0.0)]);
        let columns = Columns::new(&draft, &view, None);
        assert_eq!((columns.count(), columns.channel(MOST)), (MOST + 1, usize::MAX));
    }
}
