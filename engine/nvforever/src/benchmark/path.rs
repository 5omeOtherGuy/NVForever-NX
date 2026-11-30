//! Camera keys are in game space, so a path can be used without the runner.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::Path;

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Suite {
    pub schema_version: u32,
    pub scenes: Vec<Scene>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Scene {
    pub id: String,
    pub world: String,
    pub cell: String,
    pub hour: f32,
    pub weather: String,
    pub day: f32,
    pub warmup_secs: f64,
    pub waypoints: Vec<Waypoint>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Waypoint {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub yaw: f32,
    pub pitch: f32,
    /// Travel time from the preceding key. The first key is at zero.
    pub duration_secs: f64,
}

impl Suite {
    pub fn load(selection: &str) -> Result<(Vec<Scene>, bool), String> {
        let file = Path::new(selection);
        let builtin;
        let mut suite: Suite = match file.extension().and_then(|ext| ext.to_str()) {
            Some(ext @ ("json" | "toml")) => {
                builtin = false;
                let source =
                    std::fs::read_to_string(file).map_err(|e| format!("{selection}: {e}"))?;
                if ext == "json" {
                    serde_json::from_str(&source).map_err(|e| e.to_string())?
                } else {
                    toml::from_str(&source).map_err(|e| e.to_string())?
                }
            }
            _ if super::is_ttw(selection) => {
                builtin = false;
                let mut suite: Suite =
                    toml::from_str(include_str!("ttw.toml")).map_err(|e| e.to_string())?;
                if selection != "ttw" {
                    suite.scenes.retain(|scene| scene.id == selection);
                }
                suite
            }
            _ if super::torture::selection(selection) => {
                builtin = true;
                Suite {
                    schema_version: 1,
                    scenes: super::torture::scenes(selection),
                }
            }
            _ => {
                builtin = true;
                toml::from_str(include_str!("vanilla.toml")).map_err(|e| e.to_string())?
            }
        };
        if suite.schema_version != 1 || !(1..=32).contains(&suite.scenes.len()) {
            return Err("expected camera-path schema 1 and 1–32 scenes".into());
        }
        if builtin && !matches!(selection, "default" | "all" | "torture") {
            suite.scenes.retain(|scene| scene.id == selection);
            if suite.scenes.is_empty() {
                return Err(format!("unknown benchmark scene {selection:?}"));
            }
        }
        let mut ids = HashSet::new();
        for scene in &suite.scenes {
            scene.validate()?;
            if !ids.insert(&scene.id) {
                return Err(format!("duplicate benchmark scene {}", scene.id));
            }
        }
        Ok((suite.scenes, builtin))
    }
}

impl Scene {
    pub fn validate(&self) -> Result<(), String> {
        if !(1..=48).contains(&self.id.len())
            || !self.id.as_bytes()[0].is_ascii_lowercase()
            || !self
                .id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(format!("invalid benchmark scene id {:?}", self.id));
        }
        if [&self.world, &self.cell, &self.weather]
            .iter()
            .any(|v| v.trim().is_empty())
            || !(0.0..24.0).contains(&self.hour)
            || !self.day.is_finite()
            || self.day < 0.0
            || !(0.0..=120.0).contains(&self.warmup_secs)
        {
            return Err(format!(
                "{}: invalid world, cell, clock, weather or warmup",
                self.id
            ));
        }
        if !(2..=128).contains(&self.waypoints.len())
            || self.waypoints.iter().enumerate().any(|(i, p)| {
                ![p.x, p.y, p.z, p.yaw, p.pitch]
                    .into_iter()
                    .all(f32::is_finite)
                    || [p.x, p.y, p.z].into_iter().any(|v| v.abs() > 10_000_000.0)
                    || !(0.0..360.0).contains(&p.yaw)
                    || !(-89.0..=89.0).contains(&p.pitch)
                    || if i == 0 {
                        p.duration_secs != 0.0
                    } else {
                        !(0.01..=300.0).contains(&p.duration_secs)
                    }
            })
            || !(0.1..=300.0).contains(&self.duration())
        {
            return Err(format!("{}: invalid waypoints or path duration", self.id));
        }
        Ok(())
    }

    pub fn duration(&self) -> f64 {
        self.waypoints.iter().map(|w| w.duration_secs).sum()
    }

    pub fn pose(&self, mut elapsed: f64) -> Waypoint {
        let mut from = self.waypoints[0];
        for &to in &self.waypoints[1..] {
            if elapsed < to.duration_secs {
                let t = (elapsed / to.duration_secs).clamp(0.0, 1.0) as f32;
                let eased = t * t * (3.0 - 2.0 * t);
                let lerp = |a, b| a + (b - a) * eased;
                let turn = (to.yaw - from.yaw + 180.0).rem_euclid(360.0) - 180.0;
                return Waypoint {
                    x: lerp(from.x, to.x),
                    y: lerp(from.y, to.y),
                    z: lerp(from.z, to.z),
                    yaw: (from.yaw + turn * eased).rem_euclid(360.0),
                    pitch: lerp(from.pitch, to.pitch),
                    duration_secs: 0.0,
                };
            }
            elapsed -= to.duration_secs;
            from = to;
        }
        from
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_eased_and_heading_uses_the_short_arc() {
        let (mut scenes, _) = Suite::load("goodsprings-day").unwrap();
        let scene = &mut scenes[0];
        scene.waypoints.truncate(2);
        scene.waypoints[0].x = 0.0;
        scene.waypoints[0].yaw = 350.0;
        scene.waypoints[1].x = 64.0;
        scene.waypoints[1].yaw = 10.0;
        scene.waypoints[1].duration_secs = 4.0;
        assert_eq!(scene.pose(1.0).x, 10.0);
        assert_eq!(scene.pose(2.0).yaw, 0.0);
        assert_eq!(scene.pose(8.0), scene.waypoints[1]);
    }

    #[test]
    fn stock_suite_contains_only_unique_valid_routes() {
        let (scenes, builtin) = Suite::load("all").unwrap();
        assert!(builtin);
        assert_eq!(scenes.len(), 5);
        for scene in scenes {
            assert_eq!(Suite::load(&scene.id).unwrap().0, [scene]);
        }
        assert!(Suite::load("typo").is_err());
    }
}
