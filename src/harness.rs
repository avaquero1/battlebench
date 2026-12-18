//! The harness of a side (neutral-harness design 7): the program that runs the model's turn. Claude Code, Codex, the
//! Battle Bench neutral harness (`bbn`) or a stand-in. It is a variable of every result, so each lane names it in
//! `lane.json` (`harness: {name, version, key?, sha256?}`), the runner copies it into `match.json` and `result.json`
//! (each side's spec, plus the version the lane really saw), and every page and report reads it from there.
//!
//! A cell (the unit that gets a rating) is `harness:model:effort`. The harness's `key` (default: its name) is the part
//! that splits players: the native harnesses are recorded by version but not split by it, `bbn` sets `key: "bbn-1"` so
//! that bbn 2 is a new player. The lane (the login route: API key or plan) is a column, not part of the cell.
//!
//! Folders made before the field existed are read as design 7.2 says: `*/claude` and `plan/minimax` are Claude Code,
//! `*/codex` is Codex, `test/*` is the stand-in.

use serde_json::{json, Value};

/// A side's harness, as the pages say it.
#[derive(Clone, Debug, PartialEq)]
pub struct Harness {
    /// The program: `claude-code`, `codex`, `bbn`, `standin`.
    pub name: String,
    /// The version the lane declares (lane.json).
    pub version: String,
    /// The version the lane saw when it ran (lane-info.json), when it said.
    pub seen: Option<String>,
    /// What the cell key says about it.
    pub key: String,
    /// True when the folder had no harness field and it was worked out from the lane (design 7.2).
    pub inferred: bool,
}

/// A harness name as people read it ("Claude Code", "Codex", "Battle Bench harness").
pub fn display_name(name: &str) -> String {
    match name {
        "claude-code" => "Claude Code".into(),
        "codex" => "Codex".into(),
        "bbn" => "Battle Bench harness".into(),
        "standin" => "stand-in".into(),
        "standin-b" => "stand-in B".into(),
        other => other.to_string(),
    }
}

/// The harness an old folder's lane meant (design 7.2), with the version its match.json kept of the lane's CLI.
fn old(lane: &str, version: &str) -> Harness {
    let name = if lane.starts_with("test/") {
        "standin"
    } else if lane.ends_with("/codex") {
        "codex"
    } else if lane.ends_with("/claude") || lane == "plan/minimax" {
        "claude-code"
    } else {
        // a lane the table doesn't know: its own name, so two such lanes are two harnesses
        lane
    };
    Harness { name: name.to_string(), version: version.to_string(), seen: None, key: name.to_string(), inferred: true }
}

impl Harness {
    /// The harness field of a lane.json or of a spec (`harness` object), or None when it is not one.
    pub fn from_json(h: &Value) -> Option<Harness> {
        let name = h.get("name").and_then(Value::as_str).filter(|n| !n.is_empty())?;
        let s = |k: &str| h.get(k).and_then(Value::as_str).filter(|v| !v.is_empty()).map(String::from);
        Some(Harness { name: name.to_string(), version: s("version").unwrap_or_default(), seen: s("seen"), key: s("key").unwrap_or_else(|| name.to_string()), inferred: h.get("inferred").and_then(Value::as_bool) == Some(true) })
    }

    /// The harness of a side's spec (match.json's or result.json's). `None` for a house bot. A spec with no harness
    /// field (an old folder) is read from its lane, and from `lane_json` (match.json keeps the lane's file) for the version.
    pub fn of_spec(spec: &Value) -> Option<Harness> {
        if spec.get("kind").and_then(Value::as_str) == Some("house") {
            return None;
        }
        if let Some(h) = spec.get("harness").and_then(Harness::from_json) {
            return Some(h);
        }
        let lane = spec.get("lane").and_then(Value::as_str).unwrap_or("");
        let version = spec["lane_json"]["cli"]["version"].as_str().unwrap_or("");
        Some(old(lane, version))
    }

    /// The version to show: what the lane saw, else what it declares.
    pub fn shown_version(&self) -> &str {
        self.seen.as_deref().unwrap_or(&self.version)
    }

    /// "Claude Code 2.1.300", "Battle Bench harness 1" (design 7.1).
    pub fn label(&self) -> String {
        let v = self.shown_version();
        if v.is_empty() {
            display_name(&self.name)
        } else {
            format!("{} {v}", display_name(&self.name))
        }
    }

    /// The name the cell carries: the version is in it only for a harness whose key says so (bbn 1 is not bbn 2).
    pub fn cell_label(&self) -> String {
        match self.key.strip_prefix(&format!("{}-", self.name)) {
            Some(v) if !v.is_empty() => format!("{} {v}", display_name(&self.name)),
            _ => display_name(&self.name),
        }
    }

    /// The lane declares a version and the lane saw another.
    pub fn mismatch(&self) -> Option<String> {
        match &self.seen {
            Some(s) if !self.version.is_empty() && *s != self.version => Some(format!("the lane declares {} {} and ran {s}", display_name(&self.name), self.version)),
            _ => None,
        }
    }

    pub fn json(&self) -> Value {
        let mut j = json!({"name": self.name, "version": self.version, "key": self.key, "label": self.label()});
        if let Some(s) = &self.seen {
            j["seen"] = json!(s);
        }
        if self.inferred {
            j["inferred"] = json!(true);
        }
        j
    }
}

/// A side's spec with its harness filled in, for every reader: the result's spec, else match.json's side, and for an
/// old folder the harness worked out from the lane (with the lane's version, when match.json kept it).
pub fn side_spec(res_side: &Value, match_side: &Value) -> Value {
    let mut spec = res_side.get("spec").or(Some(match_side)).filter(|s| !s.is_null()).cloned().unwrap_or(Value::Null);
    if !spec.is_object() {
        return spec;
    }
    if spec.get("harness").and_then(Harness::from_json).is_none() {
        // match.json's side may carry the harness (a match made after the field), or at least the lane's file
        let h = match_side.get("harness").and_then(Harness::from_json).or_else(|| {
            let mut with_lane = spec.clone();
            if with_lane.get("lane_json").is_none() {
                with_lane["lane_json"] = match_side.get("lane_json").cloned().unwrap_or(Value::Null);
            }
            Harness::of_spec(&with_lane)
        });
        if let Some(h) = h {
            spec["harness"] = h.json();
        }
    }
    spec
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_folders_read_by_their_lane() {
        let h = |lane: &str| Harness::of_spec(&json!({"kind": "lane", "lane": lane, "model": "m"})).unwrap();
        for (lane, name) in [("api-key/claude", "claude-code"), ("plan/claude", "claude-code"), ("plan/minimax", "claude-code"), ("api-key/codex", "codex"), ("plan/codex", "codex"), ("test/standin", "standin"), ("test/metered", "standin")] {
            assert_eq!(h(lane).name, name, "{lane}");
            assert!(h(lane).inferred);
        }
        assert_eq!(h("api-key/mystery").name, "api-key/mystery");
        assert!(Harness::of_spec(&json!({"kind": "house", "bot": "still"})).is_none());
    }

    #[test]
    fn labels_and_keys() {
        let n = Harness::from_json(&json!({"name": "claude-code", "version": "2.1.300"})).unwrap();
        assert_eq!((n.label().as_str(), n.cell_label().as_str(), n.key.as_str()), ("Claude Code 2.1.300", "Claude Code", "claude-code"));
        let b = Harness::from_json(&json!({"name": "bbn", "version": "1", "key": "bbn-1"})).unwrap();
        assert_eq!((b.label().as_str(), b.cell_label().as_str()), ("Battle Bench harness 1", "Battle Bench harness 1"));
        let s = Harness::from_json(&json!({"name": "codex", "version": "0.178.0", "seen": "0.179.0"})).unwrap();
        assert_eq!(s.label(), "Codex 0.179.0");
        assert!(s.mismatch().is_some());
        assert!(Harness::from_json(&json!({"version": "1"})).is_none());
    }

    #[test]
    fn an_old_spec_takes_the_lane_version_from_match_json() {
        let m = json!({"kind": "lane", "lane": "api-key/claude", "model": "m", "lane_json": {"cli": {"version": "2.1.300"}}});
        let r = json!({"spec": {"kind": "lane", "lane": "api-key/claude", "model": "m"}});
        let s = side_spec(&r, &m);
        assert_eq!(s["harness"]["label"], "Claude Code 2.1.300");
    }
}
