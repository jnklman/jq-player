//! The fader taper (`lib/fader.ts`): like a mixing desk, unity at three quarters of the travel, fine steps around it,
//! the lower range compressed towards silence; stretched so the show's level limits sit at the ends of the travel.

use jq_show::{LevelLimits, SILENCE_DB};

/// Fader position (0…1) → dB at the default limits (+6 / −60); linear in between.
const TAPER: [(f64, f64); 7] =
    [(0.0, -60.0), (0.15, -40.0), (0.25, -30.0), (0.375, -20.0), (0.5, -10.0), (0.75, 0.0), (1.0, 6.0)];

/// Steps per dB a fader sets a level in.
const STEPS_PER_DB: f64 = 10.0;

/// Where `db` sits on the default taper; beyond its ends the end segments go on in a straight line.
fn position(db: f64) -> f64 {
    let last = TAPER.len() - 1;
    let i = if db <= TAPER[0].1 {
        1
    } else if db >= TAPER[last].1 {
        last
    } else {
        TAPER.iter().position(|&(_, d)| d >= db).unwrap_or(last)
    };
    let ((p0, db0), (p1, db1)) = (TAPER[i - 1], TAPER[i]);
    p0 + (db - db0) / (db1 - db0) * (p1 - p0)
}

/// The taper between the show's limits: the minimum (silence) at the bottom of the travel, the maximum at the top.
fn taper(limits: LevelLimits) -> Vec<(f64, f64)> {
    let mut points = vec![(position(limits.min_db), limits.min_db)];
    points.extend(TAPER.iter().copied().filter(|&(_, db)| db > limits.min_db && db < limits.max_db));
    points.push((position(limits.max_db), limits.max_db));
    let (bottom, top) = (points[0].0, points[points.len() - 1].0);
    points.into_iter().map(|(p, db)| ((p - bottom) / (top - bottom), db)).collect()
}

/// Fader position → dB within the show's limits; the bottom is silence (`faderToDb`).
pub fn fader_to_db(position: f64, limits: LevelLimits) -> f64 {
    let p = position.clamp(0.0, 1.0);
    if p == 0.0 {
        return SILENCE_DB;
    }
    let points = taper(limits);
    for pair in points.windows(2) {
        let ((p0, db0), (p1, db1)) = (pair[0], pair[1]);
        if p <= p1 {
            return db0 + (p - p0) / (p1 - p0) * (db1 - db0);
        }
    }
    limits.max_db
}

/// dB → fader position within the show's limits (`dbToFader`); at or below the minimum the bottom.
pub fn db_to_fader(db: f64, limits: LevelLimits) -> f64 {
    if db <= limits.min_db {
        return 0.0;
    }
    let d = db.min(limits.max_db);
    let points = taper(limits);
    for pair in points.windows(2) {
        let ((p0, db0), (p1, db1)) = (pair[0], pair[1]);
        if d <= db1 {
            return p0 + (d - db0) / (db1 - db0) * (p1 - p0);
        }
    }
    1.0
}

/// `db` rounded to the fader's resolution (`roundFaderDb`).
pub fn round_fader_db(db: f64) -> f64 {
    (db * STEPS_PER_DB).round() / STEPS_PER_DB
}

/// The fader's step in dB: the web UI's slider snaps to the positions of every level on this grid (`faderSteps`),
/// the native one works in dB on it, with the taper as its mapping.
pub const FADER_STEP_DB: f64 = 1.0 / STEPS_PER_DB;

#[cfg(test)]
mod tests {
    use super::*;

    const DEFAULT: LevelLimits = LevelLimits { max_db: 6.0, min_db: -60.0 };

    #[test]
    fn unity_sits_at_three_quarters() {
        assert!((db_to_fader(0.0, DEFAULT) - 0.75).abs() < 1e-9);
        assert!((fader_to_db(0.75, DEFAULT)).abs() < 1e-9);
        assert_eq!(fader_to_db(0.0, DEFAULT), SILENCE_DB);
        assert_eq!(db_to_fader(-60.0, DEFAULT), 0.0);
        assert_eq!(db_to_fader(SILENCE_DB, DEFAULT), 0.0);
        assert_eq!(db_to_fader(12.0, DEFAULT), 1.0);
    }

    #[test]
    fn the_limits_stretch_the_taper() {
        let limits = LevelLimits { max_db: 0.0, min_db: -40.0 };
        assert!((db_to_fader(0.0, limits) - 1.0).abs() < 1e-9);
        assert!(db_to_fader(-39.9, limits) > 0.0);
        for db in [-35.0, -20.0, -3.3, -0.1] {
            let back = fader_to_db(db_to_fader(db, limits), limits);
            assert!((back - db).abs() < 1e-9, "{db} → {back}");
        }
        assert_eq!(round_fader_db(-3.2999), -3.3);
    }
}
