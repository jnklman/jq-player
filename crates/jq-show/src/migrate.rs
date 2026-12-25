//! Brings shows and presets of the file versions before [`BASE_VERSION`](crate::BASE_VERSION) into its form, on the
//! JSON of the file, before it is read into the model. This is the only place that knows what those files looked like;
//! nothing here depends on the model, so it stays as it is when the model changes.
//!
//! What came with versions 2 to 6 were additions, so one conversion does for all of them: it changes what it finds in
//! an old form, whatever version the file has, and leaves the rest alone, also what no version allowed (reading the
//! result then fails as it would have). `show` changes what the show itself has and goes over all its cues, wherever
//! they are; [`cue`] changes one cue and those in it. A new conversion is a function on a cue's fields called in
//! [`cue`], and one on the show's called in `show`.
//!
//! The old forms:
//! - A curve was one of six names (`"decibel_slow_top"`), from version 6 on also an object where no name fitted. Now it
//!   is always the object.
//! - A sound or playlist cue had one `curve` for its fade-in and fade-out, slow at the same level, from version 6 on
//!   also `fade_in_curve` and `fade_out_curve`. Now it has only those two.
//! - The shape `slow_bottom` was slow near the quieter level, whichever way the fade went. Now it is the ease that is
//!   the same for the way the fade goes. Where that is not known (a volume cue to a level) it is the one of a fade
//!   down: the only thing a conversion changes, for such a cue that fades up.
//! - A cue's `follow: { active, when: { at } }` was `advance: { start_next, at: { at } }`, and its `repeat` was `passes`,
//!   as a playlist had a `repeat` of its own: that is its `loop` now.
//! - A sound cue's `loop_gap` was `loop_delay`.
//! - Where a position cue goes had its kind under `to`, inside a field `to`; now it is `kind`.
//! - The volume action and the effect on others `fade_out` were `fade_stop`.
//! - The show had an effect on others as a cue has, `others`, with `duck` among them. Now it has `exclusive`, on where
//!   that was `fade_out`, with its fade, scope and curve, else off; a duck's reduction and curve go. A cue's stays.
//! - A stopwatch cue's `stopwatch` was `watch`.
//! - The show's `busses` were `outputs`, without a level. A sound or playlist cue had one `output`, the id of one of
//!   them, where it has a list of `busses` now, each with a level: that is one, at 0 dB. The targets `{ bus }` were
//!   `{ output }`, and the scope `bus` of the effect on others, the cues on the same one, was `output`.
//! - A library named the oldest program it was meant for, `min_app`, which nothing read. It is passed over like any field
//!   the model does not know.

use serde_json::{Map, Value, json};

/// Converts the show in the JSON of its file.
pub(crate) fn show(show: &mut Value) {
    let Some(fields) = show.as_object_mut() else { return };
    others(fields, &as_it_is);
    exclusive(fields);
    busses(fields);
    every_cue(fields, &mut |found| cue(found, &as_it_is));
}

/// Converts a cue and, if it is a group, the cues in it. `filled` gives a string of the cue as it reads with the
/// defaults of its parameters: a preset's cue may hold placeholders. One that stands for a whole curve is replaced by
/// the curve it is by default, as a curve is no string any more, and one that gives a renamed value by that value.
pub fn cue(cue: &mut Value, filled: &dyn Fn(&str) -> String) {
    let Some(fields) = cue.as_object_mut() else { return };
    others(fields, filled);
    curves(fields, filled);
    names(fields, filled);
    sends(fields);
    if let Some(Value::Array(inner)) = fields.get_mut("cues") {
        inner.iter_mut().for_each(|inner| self::cue(inner, filled));
    }
}

/// Converts a curve that belongs to no cue, a library's.
pub fn curve(curve: &mut Value) {
    convert_curve(curve, Way::Level { up: false }, &as_it_is);
}

/// A string outside a preset has no placeholders.
fn as_it_is(text: &str) -> String {
    text.to_owned()
}

/// Calls `change` for the cues of the list and the soundboard buttons' own, not for those in groups.
fn every_cue(show: &mut Map<String, Value>, change: &mut dyn FnMut(&mut Value)) {
    if let Some(Value::Array(cues)) = show.get_mut("cues") {
        cues.iter_mut().for_each(&mut *change);
    }
    let Some(Value::Array(pages)) = show.get_mut("soundboard") else { return };
    for page in pages {
        let Some(Value::Array(buttons)) = page.get_mut("buttons") else { continue };
        buttons.iter_mut().filter_map(|button| button.get_mut("cue")).for_each(&mut *change);
    }
}

/// The effect on the other cues, of a cue or the show.
fn others(fields: &mut Map<String, Value>, filled: &dyn Fn(&str) -> String) {
    let Some(others) = fields.get_mut("others") else { return };
    if let Some(curve) = others.get_mut("curve") {
        // The others go down; the way back from a duck is the same backwards.
        convert_curve(curve, Way::Level { up: false }, filled);
    }
    if let Some(effect) = others.get_mut("effect") {
        fade_out(effect, filled);
    }
    if let Some(scope) = others.get_mut("scope")
        && scope.as_str().is_some_and(|text| filled(text) == "output")
    {
        *scope = "bus".into();
    }
}

/// The show's effect on the other cues, now its exclusive mode. One without an effect was off, as a show without
/// `exclusive` is.
fn exclusive(show: &mut Map<String, Value>) {
    let on = match show.get("others").and_then(|others| others.get("effect")).and_then(Value::as_str) {
        Some("fade_out") => true,
        Some("none" | "duck") => false,
        _ => return,
    };
    let Some(Value::Object(mut others)) = show.remove("others") else { return };
    others.remove("effect");
    others.remove("duck_db");
    if !on {
        others.remove("curve");
    }
    others.insert("on".into(), on.into());
    show.insert("exclusive".into(), others.into());
}

/// The show's outputs, now its busses.
fn busses(show: &mut Map<String, Value>) {
    rename(show, "outputs", "busses");
    let Some(Value::Array(busses)) = show.get_mut("busses") else { return };
    for bus in busses.iter_mut().filter_map(Value::as_object_mut) {
        // An output had none, so one written there meant nothing.
        bus.remove("level_db");
    }
}

/// Where a cue plays, and the targets that are all cues of an output. One the show does not have stays that.
fn sends(fields: &mut Map<String, Value>) {
    if matches!(fields.get("type").and_then(Value::as_str), Some("sound" | "playlist")) {
        rename(fields, "output", "busses");
        if let Some(output) = fields.get_mut("busses") {
            // A missing level is 0 dB.
            *output = json!([{ "bus": output.take() }]);
        }
    }
    if let Some(Value::Object(targets)) = fields.get_mut("targets") {
        rename(targets, "output", "bus");
        // No program up to 0.10 could fade one.
        targets.remove("bus_fader");
    }
}

/// The fields and values of a cue that only have another name now. A cue's fields and its type's are in one object, so
/// a name is free only once the field that had it is renamed.
fn names(fields: &mut Map<String, Value>, filled: &dyn Fn(&str) -> String) {
    match fields.get("type").and_then(Value::as_str) {
        // Before `passes` takes the name.
        Some("playlist") => rename(fields, "repeat", "loop"),
        Some("sound") => rename(fields, "loop_delay", "loop_gap"),
        Some("position") => {
            if let Some(Value::Object(to)) = fields.get_mut("to") {
                rename(to, "to", "kind");
            }
        }
        Some("stopwatch") => rename(fields, "watch", "stopwatch"),
        Some("volume") => {
            if let Some(action) = fields.get_mut("action") {
                fade_out(action, filled);
            }
        }
        _ => {}
    }
    rename(fields, "passes", "repeat");
    rename(fields, "advance", "follow");
    if let Some(Value::Object(follow)) = fields.get_mut("follow") {
        rename(follow, "start_next", "active");
        rename(follow, "at", "when");
    }
}

/// Gives the field `old` the name `new`. A field that already has it meant nothing to the programs that wrote these
/// files, so it goes, also without the old one: it would mean something now.
fn rename(fields: &mut Map<String, Value>, old: &str, new: &str) {
    fields.remove(new);
    if let Some(value) = fields.remove(old) {
        fields.insert(new.into(), value);
    }
}

/// The value `fade_stop`, now `fade_out`.
fn fade_out(value: &mut Value, filled: &dyn Fn(&str) -> String) {
    if value.as_str().is_some_and(|text| filled(text) == "fade_stop") {
        *value = "fade_out".into();
    }
}

/// The curves of a cue's own fades.
fn curves(fields: &mut Map<String, Value>, filled: &dyn Fn(&str) -> String) {
    let way = match fields.get("type").and_then(Value::as_str) {
        Some("sound" | "playlist") => {
            let present = |curve: Option<Value>| curve.filter(|curve| !curve.is_null());
            let both = present(fields.remove("curve"));
            for (key, way) in [("fade_in_curve", Way::In), ("fade_out_curve", Way::Out)] {
                // Without any of them the curves were slow at the top, which is what a missing one means now.
                if let Some(mut curve) = present(fields.remove(key)).or_else(|| both.clone()) {
                    convert_curve(&mut curve, way, filled);
                    fields.insert(key.into(), curve);
                }
            }
            return;
        }
        Some("volume") => {
            let by_step = fields.get("action").is_some_and(|action| action == "fade_by");
            let step = fields.get("volume_db").and_then(Value::as_f64);
            Way::Level { up: by_step && step.is_some_and(|step| step > 0.0) }
        }
        Some("pan" | "rate") => Way::Value,
        _ => return,
    };
    if let Some(curve) = fields.get_mut("curve") {
        convert_curve(curve, way, filled);
    }
}

/// Which way a fade goes that has a curve.
#[derive(Clone, Copy)]
enum Way {
    In,
    Out,
    /// To a level or by a step, `up` as far as that is known.
    Level {
        up: bool,
    },
    /// Of a value that is no level (pan, rate).
    Value,
}

fn convert_curve(curve: &mut Value, way: Way, filled: &dyn Fn(&str) -> String) {
    if let Value::String(name) = curve
        && let Some(named) = named(&filled(name))
    {
        *curve = named;
    }
    let Some(shape) = curve.get_mut("shape") else { return };
    let now = match (shape.as_str(), way) {
        (Some("slow_top"), Way::In) => "ease_out",
        (Some("slow_top"), Way::Out) => "ease_in",
        (Some("slow_bottom"), Way::In | Way::Level { up: true } | Way::Value) => "ease_in",
        (Some("slow_bottom"), Way::Out | Way::Level { up: false }) => "ease_out",
        _ => return,
    };
    *shape = now.into();
}

/// The curve an old name stood for.
fn named(name: &str) -> Option<Value> {
    let (domain, shape) = match name {
        "linear" => ("amplitude", "linear"),
        "s_curve" => ("amplitude", "s_curve"),
        "decibel" => ("decibel", "linear"),
        "decibel_s" => ("decibel", "s_curve"),
        "decibel_slow_top" => ("decibel", "slow_top"),
        "decibel_slow_bottom" => ("decibel", "slow_bottom"),
        _ => return None,
    };
    Some(json!({ "domain": domain, "shape": shape }))
}

#[cfg(test)]
mod tests;
