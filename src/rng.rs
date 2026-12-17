//! The one random generator of bb1: xoshiro256** seeded through splitmix64. Frozen: a map's walls depend on every bit.

#[derive(Clone, Debug)]
pub struct Rng {
    s: [u64; 4],
}

fn splitmix(x: &mut u64) -> u64 {
    *x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *x;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// A value derived from a seed and a label, for independent streams (the map, each tank's Math.random).
pub fn derive(seed: u64, label: &str) -> u64 {
    let mut x = seed;
    for b in label.bytes() {
        x = splitmix(&mut x) ^ b as u64;
    }
    splitmix(&mut x)
}

impl Rng {
    pub fn new(seed: u64) -> Rng {
        let mut x = seed;
        Rng { s: [splitmix(&mut x), splitmix(&mut x), splitmix(&mut x), splitmix(&mut x)] }
    }

    pub fn next_u64(&mut self) -> u64 {
        let s = &mut self.s;
        let out = s[1].wrapping_mul(5).rotate_left(7).wrapping_mul(9);
        let t = s[1] << 17;
        s[2] ^= s[0];
        s[3] ^= s[1];
        s[1] ^= s[2];
        s[0] ^= s[3];
        s[2] ^= t;
        s[3] = s[3].rotate_left(45);
        out
    }

    /// A whole number in lo..=hi.
    pub fn range(&mut self, lo: i64, hi: i64) -> i64 {
        assert!(lo <= hi);
        let n = (hi - lo) as u128 + 1;
        lo + ((self.next_u64() as u128 * n) >> 64) as i64
    }

    /// True with chance num / den.
    pub fn chance(&mut self, num: u64, den: u64) -> bool {
        self.range(0, den as i64 - 1) < num as i64
    }

    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.range(0, items.len() as i64 - 1) as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frozen_stream() {
        // Numbers written down when the stream was frozen. If one changes, every map of bb1 changes, and so does
        // every record made before.
        let mut r = Rng::new(31);
        let got: Vec<u64> = (0..3).map(|_| r.next_u64()).collect();
        assert_eq!(got, [13073886446125612824, 9593596067806105626, 9020391371561197522]);
        assert_eq!(derive(1, "map"), 3132239269850499924);
        assert_eq!(derive(1, "west"), 10964134406214788912);
        assert_ne!(derive(1, "map"), derive(1, "west"));
    }
}
