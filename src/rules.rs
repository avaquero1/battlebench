//! The numbers of design 1.12, in the engine's integer units: positions in thousandths of a tile ("milli"), headings in
//! tenths of a degree, speeds in milli per tick. Step 3 tunes them; `Rules::BB1` is the draft.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rules {
    pub width: i64,          // tiles
    pub height: i64,         // tiles
    pub max_ticks: u32,      // a round is at most this many ticks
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

impl Rules {
    pub const BB1: Rules = Rules {
        width: 40,
        height: 24,
        max_ticks: 1800,
        tank_radius: 450,
        armour: 100,
        speed_ahead: 100,
        speed_reverse: 50,
        accel: 10,
        decel: 20,
        hull_turn: 30,
        turret_turn: 60,
        reload: 20,
        shell_speed: 400,
        shell_substeps: 4,
        shell_radius: 100,
        muzzle: 600,
        damage: 10,
        zone_start: 900,
        zone_end: 1500,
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
