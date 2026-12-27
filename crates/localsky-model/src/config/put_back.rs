//! A source, a zone or a soil probe that is removed at once and can come back
//! whole.
//!
//! The browser takes it out ([`take_out`]) and saves what is left. It cannot
//! put it back: it never sees a password, and what pointed to a source went
//! with it. The server can ([`put_back`]), from the whole configurations it
//! keeps of every save.
//!
//! A request to put something back names it and holds nothing else. The row
//! comes whole out of one kept configuration, so a saved password returns only
//! beside the address it was saved with.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// What can be removed and put back by its id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "test-support", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Removable {
    Source,
    Zone,
    /// A soil probe, by its id (`source:<id>:<channel>` or `ha:<entity>`). Its
    /// origin still offers it, so removed means hidden and bound to no zone.
    Probe,
}

impl Removable {
    /// The word for it in a sentence.
    pub fn noun(self) -> &'static str {
        match self {
            Removable::Source => "source",
            Removable::Zone => "zone",
            Removable::Probe => "soil probe",
        }
    }
}

/// The probes that Remove keeps out of the lists.
const HIDDEN: &str = "hidden_soil_probes";

/// Take it out of the configuration, a source with everything that points to
/// it.
pub fn take_out(cfg: &mut Value, what: Removable, id: &str) {
    match what {
        Removable::Source => {
            if let Some(sources) = cfg.get_mut("sources").and_then(Value::as_array_mut) {
                sources.retain(|s| id_of(s) != Some(id));
            }
            clear_source_id_refs(cfg, id);
        }
        Removable::Zone => {
            if let Some(zones) = cfg.get_mut("zones").and_then(Value::as_object_mut) {
                zones.remove(id);
            }
        }
        Removable::Probe => {
            crate::config::soil::unbind_json(cfg, id);
            if !hidden(cfg).any(|probe| probe == id) {
                hide(cfg, id);
            }
        }
    }
}

fn hidden(cfg: &Value) -> impl Iterator<Item = &str> {
    cfg.get("ui")
        .and_then(|ui| ui.get(HIDDEN)?.as_array())
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

fn hide(cfg: &mut Value, probe: &str) {
    let Some(root) = cfg.as_object_mut() else {
        return;
    };
    let ui = root
        .entry("ui")
        .or_insert_with(|| Value::Object(Default::default()));
    if let Some(ids) = ui.as_object_mut().and_then(|ui| {
        ui.entry(HIDDEN)
            .or_insert_with(|| Value::Array(Vec::new()))
            .as_array_mut()
    }) {
        ids.push(probe.into());
    }
}

fn id_of(row: &Value) -> Option<&str> {
    row.get("id").and_then(Value::as_str)
}

/// Clear every reference to a source that is gone, so that nothing points at
/// it (which would blank a pick or a soil sensor):
///   * per-reading picks (`field_source_overrides` values == id) go, so the
///     reading falls back to Auto,
///   * the id leaves every per-reading chain, and a chain it leaves empty goes,
///   * the forecast source pin (`forecast_provider` == id) becomes null,
///   * each zone's soil bindings to it (`source:<id>:...`) go.
///
/// References to other sources stay. [`put_back`] gives back what this clears.
pub fn clear_source_id_refs(cfg: &mut Value, id: &str) {
    let Some(root) = cfg.as_object_mut() else {
        return;
    };
    // Per-reading picks: drop every field whose VALUE pins the removed id, so the
    // reading returns to Auto rather than dangling on a gone source.
    if let Some(map) = root
        .get_mut("field_source_overrides")
        .and_then(|v| v.as_object_mut())
    {
        map.retain(|_, v| v.as_str() != Some(id));
    }
    // Forecast source pin: null it if it named the removed id.
    if root.get("forecast_provider").and_then(|v| v.as_str()) == Some(id) {
        root.insert("forecast_provider".into(), Value::Null);
    }
    // Zone soil bindings: null any "source:<id>:soilmoisture_<zone>" so the zone
    // no longer references the gone source.
    let prefix = format!("source:{id}:");
    if let Some(zones) = root.get_mut("zones").and_then(|v| v.as_object_mut()) {
        for z in zones.values_mut() {
            let Some(zobj) = z.as_object_mut() else {
                continue;
            };
            let points_at_removed = zobj
                .get("soil_sensor_id")
                .and_then(|v| v.as_str())
                .is_some_and(|s| s.starts_with(&prefix));
            if let Some(probes) = zobj.get_mut("soil_probes").and_then(|v| v.as_array_mut()) {
                probes.retain(|p| {
                    !p.get("sensor_id")
                        .and_then(|v| v.as_str())
                        .is_some_and(|s| s.starts_with(&prefix))
                });
            }
            if points_at_removed {
                zobj.insert("soil_sensor_id".into(), Value::Null);
            }
        }
    }
    // Per-field chains: drop the removed id from every chain, and drop a chain
    // that becomes empty (so the field returns to Automatic order rather than
    // rendering a permanent struck-through ghost row + a false "primary is off"
    // warning in the chain editor).
    if let Some(chains) = root
        .get_mut("field_source_chains")
        .and_then(|v| v.as_object_mut())
    {
        for chain in chains.values_mut() {
            if let Some(arr) = chain.as_array_mut() {
                arr.retain(|entry| entry.as_str() != Some(id));
            }
        }
        chains.retain(|_, chain| chain.as_array().is_some_and(|a| !a.is_empty()));
    }
}

/// What became of a request to put something back.
#[cfg(feature = "ssr")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PutBack {
    Done,
    /// It is in the configuration, so nothing changed.
    AlreadyThere,
    /// No kept configuration holds it any more, so nothing changed.
    NoCopy,
}

/// Put what was removed back into `now`, from the newest of the `kept`
/// configurations (newest first) that has it. Everything else in `now` stays.
#[cfg(feature = "ssr")]
pub fn put_back(now: &mut Value, what: Removable, id: &str, kept: &[Value]) -> PutBack {
    if what == Removable::Probe {
        return probe_back(now, id, kept);
    }
    if find(now, what, id).is_some() {
        return PutBack::AlreadyThere;
    }
    let holding: Vec<&Value> = kept
        .iter()
        .filter(|cfg| find(cfg, what, id).is_some())
        .collect();
    let Some(row) = holding.first().and_then(|cfg| find(cfg, what, id)) else {
        return PutBack::NoCopy;
    };
    match what {
        Removable::Source => source_back(now, id, row, &holding),
        Removable::Zone => now["zones"][id] = row.clone(),
        Removable::Probe => {}
    }
    PutBack::Done
}

#[cfg(feature = "ssr")]
fn find<'a>(cfg: &'a Value, what: Removable, id: &str) -> Option<&'a Value> {
    match what {
        Removable::Source => cfg
            .get("sources")?
            .as_array()?
            .iter()
            .find(|s| id_of(s) == Some(id)),
        Removable::Zone => cfg.get("zones")?.as_object()?.get(id),
        Removable::Probe => None,
    }
}

#[cfg(feature = "ssr")]
fn on_a_zone(cfg: &Value, probe: &str) -> bool {
    let zones = cfg.get("zones").and_then(Value::as_object);
    zones
        .into_iter()
        .flat_map(|zones| zones.values())
        .flat_map(crate::config::soil::json_bindings)
        .any(|bound| bound.sensor_id == probe)
}

/// Removed, as `config::soil::is_hidden` tells it: a zone that uses a probe
/// wins over the list.
#[cfg(feature = "ssr")]
fn is_removed(cfg: &Value, probe: &str) -> bool {
    hidden(cfg).any(|id| id == probe) && !on_a_zone(cfg, probe)
}

/// The probe in the lists again, and on the zones it was on, where nobody
/// changed their probes since. One that is neither removed nor on a zone is
/// gone for good: its readings and its place on the gateway went with it.
#[cfg(feature = "ssr")]
fn probe_back(now: &mut Value, id: &str, kept: &[Value]) -> PutBack {
    use crate::config::soil::unbind_json;
    if !is_removed(now, id) {
        return if on_a_zone(now, id) {
            PutBack::AlreadyThere
        } else {
            PutBack::NoCopy
        };
    }
    // Every copy that still has it, newest first, without the other probes
    // that were removed since, and beside it what this removal alone left.
    let gone: Vec<String> = hidden(now)
        .filter(|other| *other != id && is_removed(now, other))
        .map(str::to_string)
        .collect();
    let copies: Vec<(Value, Value)> = kept
        .iter()
        .filter(|cfg| !is_removed(cfg, id))
        .map(|cfg| {
            let mut was = cfg.clone();
            for other in &gone {
                unbind_json(&mut was, other);
            }
            let mut left = was.clone();
            unbind_json(&mut left, id);
            (was, left)
        })
        .collect();
    fn had((was, left): &(Value, Value), zone: &str) -> bool {
        was["zones"][zone] != left["zones"][zone]
    }
    // The newest copy says which zones used it. Two probes of one zone can come
    // back in either order, so what else is on the zone may be that of an
    // older copy.
    let last = copies.first();
    let zones = last.and_then(|(was, _)| was.get("zones")?.as_object());
    for zone in zones.into_iter().flat_map(|zones| zones.keys()) {
        let of = |key| ["zones", zone.as_str(), key];
        if !last.is_some_and(|last| had(last, zone)) {
            continue;
        }
        for (was, left) in copies.iter().filter(|copy| had(copy, zone)) {
            let places: [&[&str]; 2] = [&of("soil_sensor_id"), &of("soil_probes")];
            if give_back(now, left, was, &places) {
                break;
            }
        }
    }
    if let Some(ids) = now
        .get_mut("ui")
        .and_then(|ui| ui.get_mut(HIDDEN)?.as_array_mut())
    {
        ids.retain(|hidden| hidden.as_str() != Some(id));
    }
    PutBack::Done
}

#[cfg(feature = "ssr")]
fn source_ids(cfg: &Value) -> Vec<&str> {
    cfg.get("sources")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(id_of)
        .collect()
}

/// The source at its old place, and the references its removal cleared.
#[cfg(feature = "ssr")]
fn source_back(now: &mut Value, id: &str, row: &Value, holding: &[&Value]) {
    // Two removed sources can come back in either order. What was around this
    // one is read from the newest copy that has every source of today too.
    let Some(was) = holding
        .iter()
        .find(|cfg| {
            let then = source_ids(cfg);
            source_ids(now).iter().all(|s| then.contains(s))
        })
        .or(holding.first())
    else {
        return;
    };
    let mut was = Value::clone(was);

    let before: Vec<&str> = source_ids(&was)
        .into_iter()
        .take_while(|s| *s != id)
        .collect();
    let today = source_ids(now);
    let place = today
        .iter()
        .rposition(|s| before.contains(s))
        .map_or(0, |at| at + 1);

    // `left`: what this removal alone left behind, without the sources that
    // went some other way since.
    let gone: Vec<String> = source_ids(&was)
        .into_iter()
        .filter(|s| *s != id && !today.contains(s))
        .map(str::to_string)
        .collect();
    for other in &gone {
        clear_source_id_refs(&mut was, other);
    }
    let mut left = was.clone();
    clear_source_id_refs(&mut left, id);

    // A reading has its source in one of two places, and so has a zone its
    // probes: whatever was chosen since in either one has taken the place.
    let keys = |of: &str| -> Vec<String> {
        was.get(of)
            .and_then(Value::as_object)
            .map(|map| map.keys().cloned().collect())
            .unwrap_or_default()
    };
    let (pins, chains) = ("field_source_overrides", "field_source_chains");
    // Only what still pointed to it when it was last there. A reference the
    // owner had taken away before stays away, whatever an older copy says.
    let last = holding[0];
    let mut unused = Value::clone(last);
    clear_source_id_refs(&mut unused, id);
    let mut give = |places: &[&[&str]]| {
        if places.iter().any(|p| at(last, p) != at(&unused, p)) {
            give_back(now, &left, &was, places);
        }
    };
    for field in keys(pins).iter().chain(&keys(chains)) {
        give(&[&[pins, field], &[chains, field]]);
    }
    give(&[&["forecast_provider"]]);
    for zone in &keys("zones") {
        let of = |key| ["zones", zone.as_str(), key];
        give(&[&of("soil_sensor_id"), &of("soil_probes")]);
    }
    if let Some(sources) = now.get_mut("sources").and_then(Value::as_array_mut) {
        sources.insert(place, row.clone());
    }
}

#[cfg(feature = "ssr")]
fn at<'a>(cfg: &'a Value, place: &[&str]) -> Option<&'a Value> {
    place
        .iter()
        .try_fold(cfg, |v, key| v.get(*key))
        .filter(|v| !v.is_null())
}

/// Bring back what stood in `places`, which belong together, when all of them
/// are still as the removal left them. The answer says whether they were.
#[cfg(feature = "ssr")]
fn give_back(now: &mut Value, left: &Value, was: &Value, places: &[&[&str]]) -> bool {
    if places.iter().any(|p| at(now, p) != at(left, p)) {
        return false;
    }
    for place in places {
        let Some((key, parent)) = place.split_last() else {
            continue;
        };
        let parent = parent.iter().try_fold(&mut *now, |v, key| v.get_mut(*key));
        if let (Some(before), Some(parent)) =
            (at(was, place), parent.and_then(Value::as_object_mut))
        {
            parent.insert(key.to_string(), before.clone());
        }
    }
    true
}

#[cfg(all(test, feature = "ssr"))]
mod tests {
    use super::*;
    use serde_json::json;

    /// Three sources, `gw` with everything that can point to one.
    fn config() -> Value {
        json!({
            "sources": [
                { "id": "tempest", "priority": 90 },
                { "id": "gw", "priority": 80, "config": { "host": "192.0.2.10", "password": "saved" } },
                { "id": "om", "priority": 50 }
            ],
            "field_source_overrides": { "wind_mph": "gw", "rh_pct": "om" },
            "field_source_chains": {
                "air_temp_f": ["tempest", "gw", "om"],
                "pressure_in_hg": ["gw"],
                "rain_today_in": ["om", "tempest"]
            },
            "forecast_provider": "gw",
            "zones": {
                "front": {
                    "display_name": "Front",
                    "soil_sensor_id": null,
                    "soil_probes": [{ "sensor_id": "source:gw:1" }, { "sensor_id": "source:tempest:1" }]
                },
                "back": { "soil_sensor_id": "source:gw:2", "soil_probes": [] },
                "side": { "soil_sensor_id": null, "soil_probes": [{ "sensor_id": "source:gw:3" }] },
                "bed": { "soil_sensor_id": "source:other:4", "soil_probes": [] }
            }
        })
    }

    /// Remove as a page does; the server keeps the configuration from before.
    fn remove(now: &mut Value, kept: &mut Vec<Value>, what: Removable, id: &str) {
        kept.insert(0, now.clone());
        take_out(now, what, id);
    }

    fn undo(now: &mut Value, kept: &mut Vec<Value>, what: Removable, id: &str) {
        let before = now.clone();
        assert_eq!(put_back(now, what, id, kept), PutBack::Done);
        kept.insert(0, before);
    }

    // Removing a source must CLEAR every reference to it so nothing dangles on
    // the gone id. References to another source are untouched.
    #[test]
    fn remove_clears_every_reference() {
        let mut cfg = config();
        take_out(&mut cfg, Removable::Source, "gw");
        assert_eq!(source_ids(&cfg), ["tempest", "om"]);
        assert_eq!(cfg["field_source_overrides"], json!({ "rh_pct": "om" }));
        // A chain keeps its order; one emptied by the removal goes, so the
        // reading returns to Automatic.
        assert_eq!(
            cfg["field_source_chains"],
            json!({ "air_temp_f": ["tempest", "om"], "rain_today_in": ["om", "tempest"] })
        );
        assert!(cfg["forecast_provider"].is_null());
        assert_eq!(
            cfg["zones"]["front"]["soil_probes"],
            json!([{ "sensor_id": "source:tempest:1" }])
        );
        assert!(cfg["zones"]["back"]["soil_sensor_id"].is_null());
        assert_eq!(cfg["zones"]["side"]["soil_probes"], json!([]));
        assert_eq!(cfg["zones"]["bed"], config()["zones"]["bed"]);
    }

    // Removing a source nothing references is a clean no-op (and must not panic on a
    // config missing the optional sections).
    #[test]
    fn remove_with_no_references_is_noop() {
        let mut cfg = json!({ "sources": [] });
        clear_source_id_refs(&mut cfg, "gone");
        assert_eq!(cfg, json!({ "sources": [] }));
    }

    #[test]
    fn what_was_removed_comes_back_whole_and_in_its_place() {
        use Removable::{Source, Zone};
        for (what, id) in [
            (Source, "tempest"),
            (Source, "gw"),
            (Source, "om"),
            (Zone, "front"),
            (Zone, "bed"),
        ] {
            let (mut now, mut kept) = (config(), Vec::new());
            remove(&mut now, &mut kept, what, id);
            assert_ne!(now, config(), "{id}");
            undo(&mut now, &mut kept, what, id);
            assert_eq!(now, config(), "{id}");
            // Asked again, it is there already.
            assert_eq!(put_back(&mut now, what, id, &kept), PutBack::AlreadyThere);
            assert_eq!(now, config(), "{id}");
        }
    }

    #[test]
    fn a_removed_probe_comes_back_on_its_zone_and_in_the_lists() {
        for id in [
            // One of two, the only one, and one written the old way.
            "source:gw:1",
            "source:gw:3",
            "source:gw:2",
            // On no zone.
            "ha:sensor.spare",
        ] {
            let (mut now, mut kept) = (config(), Vec::new());
            now["ui"][HIDDEN] = json!(["ha:sensor.other"]);
            let before = now.clone();
            remove(&mut now, &mut kept, Removable::Probe, id);
            assert_eq!(now["ui"][HIDDEN], json!(["ha:sensor.other", id]));
            assert_eq!(crate::config::soil::unbind_json(&mut now.clone(), id), 0);
            undo(&mut now, &mut kept, Removable::Probe, id);
            assert_eq!(now, before, "{id}");
        }
    }

    #[test]
    fn a_probe_comes_back_only_where_the_zone_was_left_alone() {
        let (mut now, mut kept) = (config(), Vec::new());
        remove(&mut now, &mut kept, Removable::Probe, "source:gw:1");
        remove(&mut now, &mut kept, Removable::Probe, "source:gw:3");
        now["zones"]["front"]["soil_probes"] = json!([{ "sensor_id": "ha:sensor.new" }]);
        now["zones"]["side"]["display_name"] = json!("Side");
        let mut want = now.clone();
        undo(&mut now, &mut kept, Removable::Probe, "source:gw:1");
        undo(&mut now, &mut kept, Removable::Probe, "source:gw:3");
        want["zones"]["side"]["soil_probes"] = config()["zones"]["side"]["soil_probes"].clone();
        want["ui"][HIDDEN] = json!([]);
        assert_eq!(now, want);
    }

    /// The probes of a zone by id, however the zone writes them.
    fn probes(cfg: &Value, zone: &str) -> Vec<String> {
        let bound = crate::config::soil::json_bindings(&cfg["zones"][zone]);
        bound.into_iter().map(|p| p.sensor_id).collect()
    }

    #[test]
    fn two_removed_probes_of_one_zone_come_back_in_either_order() {
        let (gw, tempest) = ("source:gw:1", "source:tempest:1");
        for out in [[gw, tempest], [tempest, gw]] {
            for back in [[gw, tempest], [tempest, gw]] {
                let (mut now, mut kept) = (config(), Vec::new());
                for id in out {
                    remove(&mut now, &mut kept, Removable::Probe, id);
                }
                assert!(probes(&now, "front").is_empty());
                undo(&mut now, &mut kept, Removable::Probe, back[0]);
                assert_eq!(probes(&now, "front"), [back[0]], "{out:?}, {back:?}");
                undo(&mut now, &mut kept, Removable::Probe, back[1]);
                assert_eq!(probes(&now, "front"), [gw, tempest], "{out:?}, {back:?}");
                assert_eq!(now["ui"][HIDDEN], json!([]));
            }
        }
    }

    /// The list can still name a probe that a zone uses again. Its removal
    /// starts there, not where the list began to name it.
    #[test]
    fn a_probe_a_zone_uses_again_comes_back_on_that_zone() {
        let id = "source:gw:3";
        let (mut now, mut kept) = (config(), Vec::new());
        remove(&mut now, &mut kept, Removable::Probe, id);
        now["zones"]["back"]["soil_probes"] = json!([{ "sensor_id": id }]);
        now["zones"]["back"]["soil_sensor_id"] = Value::Null;
        assert_eq!(
            put_back(&mut now, Removable::Probe, id, &kept),
            PutBack::AlreadyThere
        );
        remove(&mut now, &mut kept, Removable::Probe, id);
        assert_eq!(now["ui"][HIDDEN], json!([id]), "named once");
        undo(&mut now, &mut kept, Removable::Probe, id);
        assert_eq!(probes(&now, "back"), [id]);
        assert!(probes(&now, "side").is_empty());
    }

    /// Its readings and its place on the gateway are gone with it.
    #[test]
    fn a_probe_that_is_gone_for_good_does_not_come_back() {
        let (mut now, mut kept) = (config(), Vec::new());
        remove(&mut now, &mut kept, Removable::Probe, "source:gw:3");
        now["ui"][HIDDEN] = json!([]);
        let left = now.clone();
        let mut ask = |id| put_back(&mut now, Removable::Probe, id, &kept);
        assert_eq!(ask("source:gw:3"), PutBack::NoCopy);
        assert_eq!(ask("source:gw:1"), PutBack::AlreadyThere);
        assert_eq!(now, left);
    }

    #[test]
    fn two_removed_sources_come_back_in_either_order() {
        for (first, second) in [("tempest", "gw"), ("gw", "tempest"), ("gw", "om")] {
            for back in [[first, second], [second, first]] {
                let (mut now, mut kept) = (config(), Vec::new());
                remove(&mut now, &mut kept, Removable::Source, first);
                remove(&mut now, &mut kept, Removable::Source, second);
                for id in back {
                    undo(&mut now, &mut kept, Removable::Source, id);
                }
                assert_eq!(now, config(), "{first}, {second}, back: {back:?}");
            }
        }
    }

    #[test]
    fn a_reference_comes_back_only_where_nothing_took_its_place() {
        let (mut now, mut kept) = (config(), Vec::new());
        remove(&mut now, &mut kept, Removable::Source, "gw");
        // Chosen since. The order for wind stands where a pin was.
        now["field_source_chains"]["wind_mph"] = json!(["om"]);
        now["field_source_chains"]["air_temp_f"] = json!(["om", "tempest"]);
        now["field_source_overrides"]["pressure_in_hg"] = json!("tempest");
        now["forecast_provider"] = json!("om");
        now["zones"]["front"]["soil_probes"] = json!([{ "sensor_id": "ha:sensor.front" }]);
        now["zones"]["back"]["soil_probes"] = json!([{ "sensor_id": "ha:sensor.back" }]);
        now["zones"]["bed"]["display_name"] = json!("Rose bed");
        let mut want = now.clone();
        undo(&mut now, &mut kept, Removable::Source, "gw");

        want["sources"] = config()["sources"].clone();
        // The one place that is still empty.
        want["zones"]["side"] = config()["zones"]["side"].clone();
        assert_eq!(now, want);
    }

    #[test]
    fn a_reference_taken_away_before_the_removal_stays_away() {
        let (mut now, mut kept) = (config(), Vec::new());
        remove(&mut now, &mut kept, Removable::Source, "om");
        // Wind goes back to Automatic while gw is still there.
        kept.insert(0, now.clone());
        now["field_source_overrides"]
            .as_object_mut()
            .unwrap()
            .remove("wind_mph");
        remove(&mut now, &mut kept, Removable::Source, "gw");
        // Added again by hand, so only the oldest copy has every source of today.
        now["sources"]
            .as_array_mut()
            .unwrap()
            .push(json!({ "id": "om", "priority": 50 }));
        undo(&mut now, &mut kept, Removable::Source, "gw");
        assert_eq!(now["field_source_overrides"].get("wind_mph"), None);
        assert_eq!(now["forecast_provider"], json!("gw"));
        assert_eq!(
            now["zones"]["side"]["soil_probes"],
            config()["zones"]["side"]["soil_probes"]
        );
    }

    #[test]
    fn a_zone_that_is_gone_stays_gone_when_its_source_comes_back() {
        let (mut now, mut kept) = (config(), Vec::new());
        remove(&mut now, &mut kept, Removable::Source, "gw");
        remove(&mut now, &mut kept, Removable::Zone, "front");
        undo(&mut now, &mut kept, Removable::Source, "gw");
        let mut want = config();
        take_out(&mut want, Removable::Zone, "front");
        assert_eq!(now, want);
    }

    #[test]
    fn without_a_copy_nothing_changes() {
        let mut now = config();
        for (what, id) in [
            (Removable::Source, "unknown"),
            (Removable::Zone, "unknown"),
            // An id of the other kind.
            (Removable::Zone, "gw"),
            (Removable::Source, "front"),
        ] {
            assert_eq!(
                put_back(&mut now, what, id, &[config()]),
                PutBack::NoCopy,
                "{id}"
            );
        }
        assert_eq!(now, config());
    }
}
