//! The numbers of design 1.12, in the engine's integer units: positions in thousandths of a tile ("milli"), headings in
//! tenths of a degree, speeds in milli per tick. Tuned against the house bots (tuning.md).

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rules {
    pub width: i64,          // tiles
    pub height: i64,         // tiles
    pub max_ticks: u32,      // a battle is at most this many ticks
    pub tank_radius: i64,    // milli
    pub armour: i32,
    pub speed_ahead: i64,    // milli per tick at drive 1
    pub speed_reverse: i64,  // milli per tick at drive -1
    pub accel: i64,          // milli per tick, each tick, when speeding up
    pub decel: i64,          // when slowing down or changing direction
    pub hull_turn: i32,      // tenths of a degree per tick
    pub turret_turn: i32,
    pub reload: i32,         // ticks
    pub shell_speed: i64,    // milli per tick
    pub shell_substeps: i64, // checks per tick
    pub shell_radius: i64,   // milli
    pub muzzle: i64,         // milli from the tank's centre
    pub damage: i32,
    pub zone_start: u32,     // tick the zone starts to close
    pub zone_end: u32,       // tick it reaches the final square
    pub zone_final: [i64; 4], // x1, y1, x2, y2 in milli; must be centred on the arena
    pub zone_damage: i32,    // armour per tick outside
}

pub const TILE: i64 = 1000;

/// A decimal like "0.45" or "-3" as a whole number of 10^-places: fixed("0.45", 3) = 450. Exact, no floats.
pub fn fixed(s: &str, places: u32) -> Result<i64, String> {
    let bad = || format!("not a decimal with at most {places} places: {s:?}");
    let (neg, t) = match s.strip_prefix('-') {
        Some(t) => (true, t),
        None => (false, s),
    };
    let (int, frac) = t.split_once('.').unwrap_or((t, ""));
    if int.is_empty() && frac.is_empty() || frac.len() > places as usize || !(int.chars().chain(frac.chars())).all(|c| c.is_ascii_digit()) {
        return Err(bad());
    }
    let mut v: i64 = if int.is_empty() { 0 } else { int.parse().map_err(|_| bad())? };
    for i in 0..places as usize {
        v = v * 10 + frac.as_bytes().get(i).map(|b| (b - b'0') as i64).unwrap_or(0);
    }
    Ok(if neg { -v } else { v })
}

impl Rules {
    pub const BB1: Rules = Rules {
        width: 40,
        height: 24,
        max_ticks: 1800,
        tank_radius: 450,
        armour: 140, // the first draft had 100 (tuning.md)
        speed_ahead: 100,
        speed_reverse: 50,
        accel: 10,
        decel: 20,
        hull_turn: 30,
        turret_turn: 60,
        reload: 40, // the first draft had 20 (tuning.md)
        shell_speed: 400,
        shell_substeps: 4,
        shell_radius: 100,
        muzzle: 600,
        damage: 10,
        zone_start: 850, // the first draft had 900
        zone_end: 1450,  // the first draft had 1500
        zone_final: [17_000, 9_000, 23_000, 15_000],
        zone_damage: 1,
    };

    pub fn w_milli(&self) -> i64 {
        self.width * TILE
    }
    pub fn h_milli(&self) -> i64 {
        self.height * TILE
    }

    /// The safe area after tick `t` has been played (x1, y1, x2, y2, milli). It shrinks evenly from the whole arena.
    /// Each side moves by the same integer amount, so the area stays centred and the 180° turn keeps it.
    pub fn zone_at(&self, t: u32) -> [i64; 4] {
        let len = (self.zone_end - self.zone_start) as i64;
        let f = (t as i64 - self.zone_start as i64).clamp(0, len);
        let [fx1, fy1, _, _] = self.zone_final;
        let dx = fx1 * f / len;
        let dy = fy1 * f / len;
        [dx, dy, self.w_milli() - dx, self.h_milli() - dy]
    }

    /// The 180° turn about the arena's centre.
    pub fn rot(&self, x: i64, y: i64) -> (i64, i64) {
        (self.w_milli() - x, self.h_milli() - y)
    }

    /// These rules with some numbers changed, for tuning: `"reload=15,shell_speed=0.5,zone_final=16:8:24:16"`. Values are
    /// in the units of design 1.12 (tiles, tiles per tick, degrees, ticks), as `to_json` writes them.
    pub fn with(&self, spec: &str) -> Result<Rules, String> {
        let mut r = self.clone();
        for kv in spec.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let (k, v) = kv.split_once('=').ok_or_else(|| format!("{kv:?}: expected key=value"))?;
            let m = || fixed(v, 3);
            let d = || fixed(v, 1).map(|x| x as i32);
            let n = || v.parse::<i64>().map_err(|_| format!("{k}: not a whole number: {v:?}"));
            match k {
                "max_ticks" => r.max_ticks = n()? as u32,
                "tank_radius" => r.tank_radius = m()?,
                "armour" => r.armour = n()? as i32,
                "speed_ahead" => r.speed_ahead = m()?,
                "speed_reverse" => r.speed_reverse = m()?,
                "accel" => r.accel = m()?,
                "decel" => r.decel = m()?,
                "hull_turn" => r.hull_turn = d()?,
                "turret_turn" => r.turret_turn = d()?,
                "reload" => r.reload = n()? as i32,
                "shell_speed" => r.shell_speed = m()?,
                "shell_radius" => r.shell_radius = m()?,
                "muzzle" => r.muzzle = m()?,
                "damage" => r.damage = n()? as i32,
                "zone_start" => r.zone_start = n()? as u32,
                "zone_end" => r.zone_end = n()? as u32,
                "zone_damage" => r.zone_damage = n()? as i32,
                "zone_final" => {
                    let p: Vec<i64> = v.split(':').map(|x| fixed(x, 3)).collect::<Result<_, _>>()?;
                    r.zone_final = p.try_into().map_err(|_| "zone_final needs x1:y1:x2:y2".to_string())?;
                }
                _ => return Err(format!("unknown rule {k:?}")),
            }
        }
        if r.shell_speed % r.shell_substeps != 0 {
            return Err("shell_speed must split into 4 equal sub-steps (a multiple of 0.004)".into());
        }
        let [x1, y1, x2, y2] = r.zone_final;
        if x1 + x2 != r.w_milli() || y1 + y2 != r.h_milli() || x1 >= x2 || y1 >= y2 {
            return Err("zone_final must be centred on the arena".into());
        }
        Ok(r)
    }

    /// The rules as JSON, for map.json and the replay.
    pub fn to_json(&self) -> String {
        format!(
            concat!(
                "{{\"width\":{},\"height\":{},\"max_ticks\":{},\"tank_radius\":{},\"armour\":{},\"speed_ahead\":{},",
                "\"speed_reverse\":{},\"accel\":{},\"decel\":{},\"hull_turn\":{},\"turret_turn\":{},\"reload\":{},",
                "\"shell_speed\":{},\"shell_radius\":{},\"muzzle\":{},\"damage\":{},\"zone_start\":{},\"zone_end\":{},",
                "\"zone_final\":[{},{},{},{}],\"zone_damage\":{}}}"
            ),
            self.width,
            self.height,
            self.max_ticks,
            crate::fmt::milli(self.tank_radius),
            self.armour,
            crate::fmt::milli(self.speed_ahead),
            crate::fmt::milli(self.speed_reverse),
            crate::fmt::milli(self.accel),
            crate::fmt::milli(self.decel),
            crate::fmt::deci(self.hull_turn as i64),
            crate::fmt::deci(self.turret_turn as i64),
            self.reload,
            crate::fmt::milli(self.shell_speed),
            crate::fmt::milli(self.shell_radius),
            crate::fmt::milli(self.muzzle),
            self.damage,
            self.zone_start,
            self.zone_end,
            crate::fmt::milli(self.zone_final[0]),
            crate::fmt::milli(self.zone_final[1]),
            crate::fmt::milli(self.zone_final[2]),
            crate::fmt::milli(self.zone_final[3]),
            self.zone_damage
        )
    }
}
