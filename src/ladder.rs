//! The rating (design 5.2): a Bradley–Terry maximum-likelihood fit on the Elo scale (400 points = odds of 10 to 1),
//! with a bootstrap over matches for the 95% intervals.
//!
//! Every round is one game; a draw counts as half a win and half a loss. Some players can be fixed (the house bots,
//! once their ratings are frozen); without fixed players `still` is pinned at 0, and without `still` the scale's zero
//! is the players' prior centre. A weak normal prior (SD 1,000 points around 0, the level of `still`) keeps a perfect
//! record finite: a cell that won every round still gets a number, a few hundred points above what it beat, and a
//! wide interval. The fit is Newton's method on the penalised log-likelihood, which is concave, so it has one answer
//! and the order of the games never matters.

use crate::rng::Rng;

/// Points on the Elo scale per natural-log unit of strength: 400 / ln 10.
pub const ELO: f64 = 400.0 / std::f64::consts::LN_10;
/// The prior's standard deviation, in points.
pub const PRIOR_SD: f64 = 1000.0;

/// One game: `a` scored `score` against `b` (1 win, 0.5 draw, 0 loss). `group` is the unit the bootstrap resamples
/// (a match: its rounds are not independent).
#[derive(Clone, Copy, Debug)]
pub struct Game {
    pub a: usize,
    pub b: usize,
    pub score: f64,
    pub group: usize,
}

/// Ratings in points, one per player; `fixed[i]` holds a player's rating where it is not fitted.
pub fn fit(players: usize, games: &[Game], fixed: &[Option<f64>]) -> Vec<f64> {
    fit_weighted(players, games.iter().map(|g| (g, 1.0)), fixed)
}

fn fit_weighted<'a>(players: usize, games: impl Iterator<Item = (&'a Game, f64)> + Clone, fixed: &[Option<f64>]) -> Vec<f64> {
    let free: Vec<usize> = (0..players).filter(|&i| fixed.get(i).copied().flatten().is_none()).collect();
    let mut x: Vec<f64> = (0..players).map(|i| fixed.get(i).copied().flatten().unwrap_or(0.0) / ELO).collect();
    if free.is_empty() {
        return x.iter().map(|v| v * ELO).collect();
    }
    let lambda = (ELO / PRIOR_SD).powi(2);
    let pos: Vec<Option<usize>> = (0..players).map(|i| free.iter().position(|&f| f == i)).collect();
    let n = free.len();
    let objective = |x: &[f64]| -> f64 {
        let mut l = 0.0;
        for (g, w) in games.clone() {
            let d = x[g.a] - x[g.b];
            // log σ(d) = -ln(1 + e^-d), written so it neither overflows nor loses precision
            let ls = |d: f64| if d > 0.0 { -(-d).exp().ln_1p() } else { d - d.exp().ln_1p() };
            l += w * (g.score * ls(d) + (1.0 - g.score) * ls(-d));
        }
        l - 0.5 * lambda * free.iter().map(|&i| x[i] * x[i]).sum::<f64>()
    };
    for _ in 0..100 {
        let mut grad = vec![0.0; n];
        let mut hess = vec![vec![0.0; n]; n];
        for (k, &i) in free.iter().enumerate() {
            grad[k] = -lambda * x[i];
            hess[k][k] = lambda;
        }
        for (g, w) in games.clone() {
            let p = 1.0 / (1.0 + (x[g.b] - x[g.a]).exp());
            let (gr, h) = (w * (g.score - p), w * p * (1.0 - p));
            if let Some(ka) = pos[g.a] {
                grad[ka] += gr;
                hess[ka][ka] += h;
            }
            if let Some(kb) = pos[g.b] {
                grad[kb] -= gr;
                hess[kb][kb] += h;
            }
            if let (Some(ka), Some(kb)) = (pos[g.a], pos[g.b]) {
                hess[ka][kb] -= h;
                hess[kb][ka] -= h;
            }
        }
        // hess is the negative Hessian: positive definite (the prior adds lambda on the diagonal).
        let step = solve(hess, grad.clone());
        let before = objective(&x);
        let mut t = 1.0;
        loop {
            let mut y = x.clone();
            for (k, &i) in free.iter().enumerate() {
                y[i] += t * step[k];
            }
            if objective(&y) >= before - 1e-12 || t < 1e-6 {
                x = y;
                break;
            }
            t /= 2.0;
        }
        if step.iter().map(|s| (t * s).abs()).fold(0.0, f64::max) < 1e-10 {
            break;
        }
    }
    x.iter().map(|v| v * ELO).collect()
}

/// Gaussian elimination with partial pivoting (the systems are a few dozen players at most).
fn solve(mut a: Vec<Vec<f64>>, mut b: Vec<f64>) -> Vec<f64> {
    let n = b.len();
    for c in 0..n {
        let p = (c..n).max_by(|&i, &j| a[i][c].abs().total_cmp(&a[j][c].abs())).unwrap();
        a.swap(c, p);
        b.swap(c, p);
        let d = a[c][c];
        if d.abs() < 1e-300 {
            continue;
        }
        for r in c + 1..n {
            let f = a[r][c] / d;
            if f != 0.0 {
                for k in c..n {
                    a[r][k] -= f * a[c][k];
                }
                b[r] -= f * b[c];
            }
        }
    }
    let mut x = vec![0.0; n];
    for r in (0..n).rev() {
        let s: f64 = (r + 1..n).map(|k| a[r][k] * x[k]).sum();
        x[r] = if a[r][r].abs() < 1e-300 { 0.0 } else { (b[r] - s) / a[r][r] };
    }
    x
}

/// A fit with its bootstrap: the ratings, and the 2.5th and 97.5th percentiles over `resamples` refits on groups drawn
/// with replacement (seeded, so the same games give the same intervals).
#[derive(Clone, Debug)]
pub struct Rated {
    pub rating: Vec<f64>,
    pub lo: Vec<f64>,
    pub hi: Vec<f64>,
    pub resamples: usize,
}

pub fn bootstrap(players: usize, games: &[Game], fixed: &[Option<f64>], resamples: usize, seed: u64) -> Rated {
    let rating = fit(players, games, fixed);
    let mut groups: Vec<usize> = games.iter().map(|g| g.group).collect();
    groups.sort_unstable();
    groups.dedup();
    let mut samples: Vec<Vec<f64>> = vec![Vec::with_capacity(resamples); players];
    let mut rng = Rng::new(seed);
    let mut weight = std::collections::HashMap::new();
    for _ in 0..resamples {
        weight.clear();
        for _ in 0..groups.len() {
            let g = groups[(rng.next_u64() % groups.len() as u64) as usize];
            *weight.entry(g).or_insert(0.0) += 1.0;
        }
        let it = games.iter().filter_map(|g| weight.get(&g.group).map(|w| (g, *w)));
        let mut present = vec![false; players];
        for (g, _) in it.clone() {
            present[g.a] = true;
            present[g.b] = true;
        }
        // A player with no chain of games to a fixed player in this resample has no rating in it: the prior's 0 would
        // stand for it. (Without a fixed player the zero is the prior's centre and every player counts.)
        let resampled: Vec<Game> = it.clone().map(|(g, _)| *g).collect();
        let tied = linked(players, &resampled, fixed);
        let r = fit_weighted(players, it, fixed);
        // A player with no game in this resample has no rating in it (not the prior's 0).
        for (i, v) in r.into_iter().enumerate() {
            if (present[i] && tied[i]) || fixed.get(i).copied().flatten().is_some() {
                samples[i].push(v);
            }
        }
    }
    let pct = |v: &mut Vec<f64>, p: f64| -> f64 {
        v.sort_by(f64::total_cmp);
        if v.is_empty() {
            return f64::NAN;
        }
        // the nearest rank
        v[((v.len() as f64 * p).ceil() as usize).clamp(1, v.len()) - 1]
    };
    let (mut lo, mut hi) = (vec![], vec![]);
    for (i, s) in samples.iter_mut().enumerate() {
        if s.is_empty() {
            lo.push(rating[i]);
            hi.push(rating[i]);
        } else {
            lo.push(pct(s, 0.025));
            hi.push(pct(s, 0.975));
        }
    }
    Rated { rating, lo, hi, resamples }
}

/// Which players are tied to the scale's zero by a chain of games: those linked to a fixed player, or to player
/// `zero` when none is fixed. Without either, all are linked (the zero is the prior's centre).
pub fn linked(players: usize, games: &[Game], fixed: &[Option<f64>]) -> Vec<bool> {
    let mut seen: Vec<bool> = (0..players).map(|i| fixed.get(i).copied().flatten().is_some()).collect();
    if !seen.iter().any(|&x| x) {
        return vec![true; players];
    }
    loop {
        let mut grew = false;
        for g in games {
            if seen[g.a] != seen[g.b] {
                seen[g.a] = true;
                seen[g.b] = true;
                grew = true;
            }
        }
        if !grew {
            return seen;
        }
    }
}

/// The groups of players that have games between them, each group a list of player numbers (a player with no game is
/// a group alone). Ratings in different groups sit on the same scale only by the prior's centre: they cannot be
/// compared unless a fixed player ties them.
pub fn components(players: usize, games: &[Game]) -> Vec<Vec<usize>> {
    let mut root: Vec<usize> = (0..players).collect();
    fn find(root: &mut [usize], mut i: usize) -> usize {
        while root[i] != i {
            root[i] = root[root[i]];
            i = root[i];
        }
        i
    }
    for g in games {
        let (a, b) = (find(&mut root, g.a), find(&mut root, g.b));
        if a != b {
            root[a.max(b)] = a.min(b);
        }
    }
    let mut out: Vec<Vec<usize>> = vec![];
    let mut at: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
    for i in 0..players {
        let r = find(&mut root, i);
        let k = *at.entry(r).or_insert_with(|| {
            out.push(vec![]);
            out.len() - 1
        });
        out[k].push(i);
    }
    out
}

/// Two cells look too close to call when their intervals overlap by more than half (of the narrower one). A rule of
/// thumb for reading a table, not a test of significance.
pub fn too_close(a: (f64, f64), b: (f64, f64)) -> bool {
    let overlap = a.1.min(b.1) - a.0.max(b.0);
    let narrow = (a.1 - a.0).min(b.1 - b.0);
    overlap > 0.0 && (narrow <= 0.0 || overlap > narrow / 2.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Games drawn from known strengths: the fit finds them back, within the bootstrap's intervals.
    #[test]
    fn the_fit_finds_known_strengths_back() {
        let truth = [0.0, 150.0, 300.0, 450.0];
        let mut rng = Rng::new(7);
        let mut games = vec![];
        for g in 0..3000 {
            let a = (rng.next_u64() % 4) as usize;
            let b = (a + 1 + (rng.next_u64() % 3) as usize) % 4;
            let p = 1.0 / (1.0 + 10f64.powf((truth[b] - truth[a]) / 400.0));
            let u = (rng.next_u64() >> 11) as f64 / (1u64 << 53) as f64;
            games.push(Game { a, b, score: if u < p { 1.0 } else { 0.0 }, group: g / 5 });
        }
        let r = bootstrap(4, &games, &[Some(0.0), None, None, None], 200, 1);
        for i in 0..4 {
            assert!((r.rating[i] - truth[i]).abs() < 40.0, "{i}: {} vs {}", r.rating[i], truth[i]);
            assert!(r.lo[i] <= r.rating[i] && r.rating[i] <= r.hi[i], "{i}: {:?}", (r.lo[i], r.rating[i], r.hi[i]));
            assert!(r.lo[i] - 1.0 <= truth[i] && truth[i] <= r.hi[i] + 1.0, "{i}: {} not in {:?}", truth[i], (r.lo[i], r.hi[i]));
        }
        assert_eq!((r.lo[0], r.hi[0]), (0.0, 0.0));
    }

    /// 400 points are odds of 10 to 1; a draw is half a win; a perfect record stays finite.
    #[test]
    fn the_scale_draws_and_perfect_records() {
        let mut games = vec![];
        for i in 0..1100 {
            games.push(Game { a: 1, b: 0, score: if i < 1000 { 1.0 } else { 0.0 }, group: i });
        }
        let r = fit(2, &games, &[Some(0.0), None]);
        assert!((r[1] - 400.0).abs() < 2.0, "{}", r[1]);
        let draws: Vec<Game> = (0..50).map(|i| Game { a: 0, b: 1, score: 0.5, group: i }).collect();
        let r = fit(2, &draws, &[Some(0.0), None]);
        assert!(r[1].abs() < 1e-6, "{}", r[1]);
        let wins: Vec<Game> = (0..5).map(|i| Game { a: 1, b: 0, score: 1.0, group: i }).collect();
        let r = fit(2, &wins, &[Some(0.0), None]);
        assert!(r[1].is_finite() && r[1] > 300.0 && r[1] < 1500.0, "{}", r[1]);
    }

    #[test]
    fn players_without_a_chain_to_the_zero_are_not_linked() {
        let games = [Game { a: 0, b: 1, score: 1.0, group: 0 }, Game { a: 2, b: 3, score: 0.5, group: 1 }];
        assert_eq!(linked(4, &games, &[Some(0.0), None, None, None]), vec![true, true, false, false]);
        assert_eq!(linked(4, &games, &[None; 4]), vec![true; 4]);
    }

    /// A resample without a player's match leaves the player out of that resample, so a cell's interval is not pulled
    /// toward the prior's 0.
    #[test]
    fn a_resample_without_a_player_does_not_count_for_it() {
        let mut games = vec![];
        for m in 0..6 {
            for r in 0..5 {
                games.push(Game { a: 1, b: 0, score: if r < 4 { 1.0 } else { 0.0 }, group: m });
            }
        }
        games.push(Game { a: 2, b: 0, score: 1.0, group: 6 });
        let r = bootstrap(3, &games, &[Some(0.0), None, None], 300, 3);
        assert!(r.lo[1] > 100.0, "{:?}", r);
        // Player 2's one match is missing from about a third of the resamples; those do not count as 0.
        assert!(r.lo[2] > 300.0, "{:?}", r);
    }

    /// A resample that loses the one match tying a player to the fixed player leaves that player out of it: the prior's
    /// 0 must not stand in for a rating the resample cannot give.
    #[test]
    fn a_resample_that_cuts_the_chain_to_the_fixed_player_does_not_count() {
        // Player 1 beat the fixed player 0 in one match; player 2 beat player 1 in ten.
        let mut games = vec![Game { a: 1, b: 0, score: 1.0, group: 0 }];
        for m in 1..=10 {
            for _ in 0..3 {
                games.push(Game { a: 2, b: 1, score: 1.0, group: m });
            }
        }
        let r = bootstrap(3, &games, &[Some(0.0), None, None], 400, 5);
        // About a third of the resamples lack match 0: without the rule player 1 would be rated far below 0 in them.
        assert!(r.lo[1] > 0.0, "{:?}", r);
        assert!(r.lo[2] > r.lo[1], "{:?}", r);
    }

    /// How often the 95% interval holds the true rating, by the number of matches (5 rounds each; true rating 300
    /// above a fixed player, so a round is won 85% of the time). Run it with
    /// `cargo test --release --lib interval_coverage -- --ignored --nocapture`. It is where the report's "fewer than
    /// 10 matches: rough" comes from; it asserts only that the interval is no better than 95% at 2 matches.
    #[test]
    #[ignore]
    fn interval_coverage_by_matches() {
        let truth = 300.0;
        let p = 1.0 / (1.0 + 10f64.powf(-truth / 400.0));
        let mut rng = Rng::new(11);
        let mut unit = move || (rng.next_u64() >> 11) as f64 / (1u64 << 53) as f64;
        let mut at_two = 1.0;
        for n in [2usize, 3, 5, 10, 20, 40] {
            let (mut held, mut width, runs) = (0, 0.0, 200);
            for run in 0..runs {
                let games: Vec<Game> = (0..n).flat_map(|m| (0..5).map(move |_| m)).map(|m| Game { a: 1, b: 0, score: 0.0, group: m }).collect();
                let games: Vec<Game> = games.into_iter().map(|g| Game { score: if unit() < p { 1.0 } else { 0.0 }, ..g }).collect();
                let r = bootstrap(2, &games, &[Some(0.0), None], 200, run as u64 + 1);
                held += (r.lo[1] <= truth && truth <= r.hi[1]) as usize;
                width += r.hi[1] - r.lo[1];
            }
            let cover = held as f64 / runs as f64;
            println!("{n:>3} matches: the interval holds the true rating {:.0}% of {runs} runs, mean width {:.0} points", cover * 100.0, width / runs as f64);
            if n == 2 {
                at_two = cover;
            }
        }
        assert!(at_two < 0.95, "{at_two}");
    }

    #[test]
    fn components_find_the_players_that_never_met() {
        let games = [Game { a: 0, b: 1, score: 1.0, group: 0 }, Game { a: 1, b: 2, score: 0.5, group: 1 }, Game { a: 3, b: 4, score: 1.0, group: 2 }];
        assert_eq!(components(6, &games), vec![vec![0, 1, 2], vec![3, 4], vec![5]]);
        assert_eq!(components(3, &games[..2]).len(), 1);
    }

    #[test]
    fn too_close_to_call() {
        assert!(too_close((0.0, 100.0), (40.0, 140.0)));
        assert!(!too_close((0.0, 100.0), (60.0, 160.0)));
        assert!(!too_close((0.0, 100.0), (200.0, 300.0)));
    }
}
