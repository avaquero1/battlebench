//! The replay page and the season page (design 6, 5.4, 5.8), made from real match folders: a stand-in against a house
//! bot (all five rounds, breaks with notes and script changes) and a side that refuses (no rounds). The page must carry
//! everything itself (no request of any kind), stay under 1 MB, hold the record exactly, and go where the settings say.
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use battlebench::viewer::{lines_changed, unpack};
use serde_json::Value;

mod common;

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn run(args: &[&str], config: &Path) -> String {
    let o = Command::new("nice")
        .args(["-n", "19", env!("CARGO_BIN_EXE_battlebench")])
        .args(args)
        .env("BB_QUIET", "1")
        .env("BB_CONFIG", config)
        .env_remove("BB_HOOK")
        .output()
        .unwrap();
    assert!(o.status.success(), "{args:?}: {}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).to_string()
}

/// The two match folders, played once for every test here (one match at a time).
fn matches() -> &'static (PathBuf, PathBuf) {
    static M: OnceLock<(PathBuf, PathBuf)> = OnceLock::new();
    M.get_or_init(|| {
        let base = repo().join("target/test-view");
        let _ = std::fs::remove_dir_all(&base);
        let config = repo().join("config.example.json");
        let a = base.join("matches/standin-vs-house");
        let b = base.join("matches/refused");
        run(&["match", "--a", "test/standin:ok", "--b", &format!("house:{}", common::top_bot()), "--deal", "test", "--id", "standin-vs-house", "--out", a.to_str().unwrap()], &config);
        run(&["match", "--a", "test/standin:refuse", "--b", "house:still", "--deal", "test", "--id", "refused", "--out", b.to_str().unwrap()], &config);
        (a, b)
    })
}

/// A settings file whose pages go to `views` and are linked into `links`.
fn settings(name: &str) -> (PathBuf, PathBuf, PathBuf) {
    let dir = repo().join("target/test-view").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut v: Value = serde_json::from_str(&std::fs::read_to_string(repo().join("config.example.json")).unwrap()).unwrap();
    v["views"] = dir.join("views").to_str().unwrap().into();
    v["view_links"] = dir.join("links").to_str().unwrap().into();
    let f = dir.join("settings.json");
    std::fs::write(&f, v.to_string()).unwrap();
    (f, dir.join("views"), dir.join("links"))
}

fn page_data(page: &str) -> Value {
    let start = page.find("<script type=\"application/json\" id=\"data\">").unwrap();
    let rest = &page[start..];
    let body = &rest[rest.find('>').unwrap() + 1..rest.find("</script>").unwrap()];
    serde_json::from_str(&body.replace("<\\/", "</")).unwrap()
}

#[test]
fn a_match_page_is_self_contained_small_and_where_the_settings_say() {
    let (a, b) = matches();
    let (config, views, links) = settings("pages");
    let out = run(&["view", a.to_str().unwrap(), b.to_str().unwrap()], &config);
    assert!(out.contains("standin-vs-house.html"), "{out}");
    let file = views.join("standin-vs-house.html");
    let page = std::fs::read_to_string(&file).unwrap();
    // Under 1 MB for a five-round match.
    assert!(page.len() < 1_000_000, "{} bytes", page.len());
    // Nothing is fetched: no link, image, frame or script source, no web address, and every url() is data.
    for bad in ["http://", "https://", "<link", "<img", "<iframe", " src=", "@import", "fetch(", "XMLHttpRequest", "WebSocket"] {
        assert!(!page.contains(bad), "the page holds {bad:?}");
    }
    for (i, _) in page.match_indices("url(") {
        assert!(page[i..].starts_with("url(data:"), "{}", &page[i..i + 40]);
    }
    // No machine path: not the match folder, not the home folder.
    assert!(!page.contains(a.to_str().unwrap()));
    if let Some(home) = std::env::var_os("HOME") {
        assert!(!page.contains(home.to_str().unwrap()));
    }
    // Geist is embedded, so its licence is beside the page, and the page is linked where the settings say.
    assert!(page.contains("font-family:Geist"));
    let ofl = std::fs::read_to_string(views.join("OFL.txt")).unwrap();
    assert!(ofl.contains("SIL OPEN FONT LICENSE") && ofl.contains("Geist"));
    assert_eq!(std::fs::read_link(links.join("standin-vs-house.html")).unwrap(), std::path::absolute(&file).unwrap());
    // A match with no rounds still has a page.
    let refused = page_data(&std::fs::read_to_string(views.join("refused.html")).unwrap());
    assert_eq!(refused["rounds"].as_array().unwrap().len(), 0);
    assert_eq!(refused["sides"][0]["label"], "refused");
}

#[test]
fn the_page_holds_the_record_exactly() {
    let (a, _) = matches();
    let (page, d) = battlebench::viewer::match_page(a).unwrap();
    assert_eq!(page_data(&page), d);
    let result: Value = serde_json::from_str(&std::fs::read_to_string(a.join("result.json")).unwrap()).unwrap();
    let rounds = d["rounds"].as_array().unwrap();
    assert_eq!(rounds.len(), 5);
    for (k, r) in rounds.iter().enumerate() {
        let dir = a.join("rounds").join((k + 1).to_string());
        let csv = std::fs::read_to_string(dir.join("ticks.csv")).unwrap();
        // ticks.csv: tick,tank,x,y,hull,speed,turret,armour,reload,sees (west, then east, each tick).
        for (t, tank) in ["west", "east"].iter().enumerate() {
            let rows: Vec<Vec<&str>> = csv.lines().skip(1).map(|l| l.split(',').collect::<Vec<_>>()).filter(|c| c[1] == *tank).collect();
            assert_eq!(rows.len() as u64, r["n"].as_u64().unwrap());
            let sum = |key: &str, wrap: bool| -> Vec<i64> {
                let mut v = 0;
                unpack(r["tanks"][t][key].as_str().unwrap())
                    .into_iter()
                    .map(|d| {
                        v += d;
                        if wrap {
                            v = v.rem_euclid(3600);
                        }
                        v
                    })
                    .collect()
            };
            let milli = |s: &str| (s.parse::<f64>().unwrap() * 1000.0).round() as i64;
            let deci = |s: &str| (s.parse::<f64>().unwrap() * 10.0).round() as i64;
            assert_eq!(sum("x", false), rows.iter().map(|c| milli(c[2])).collect::<Vec<_>>());
            assert_eq!(sum("y", false), rows.iter().map(|c| milli(c[3])).collect::<Vec<_>>());
            assert_eq!(sum("h", true), rows.iter().map(|c| deci(c[4])).collect::<Vec<_>>());
            assert_eq!(sum("tu", true), rows.iter().map(|c| deci(c[6])).collect::<Vec<_>>());
            assert_eq!(sum("a", false), rows.iter().map(|c| c[7].parse::<i64>().unwrap()).collect::<Vec<_>>());
        }
        // Every shell, and the winner by side (A or B, not west or east).
        let shells = std::fs::read_to_string(dir.join("shells.csv")).unwrap().lines().count() - 1;
        assert_eq!(r["shells"].as_array().unwrap().len(), shells);
        let w = result["rounds"][k]["winner"].as_str();
        assert_eq!(r["winner"].as_u64(), w.map(|w| if w == "A" { 0 } else { 1 }));
        // The marks the stand-in's script drew are all there.
        let marks = std::fs::read_to_string(dir.join("marks.csv")).unwrap().lines().count() - 1;
        let packed: usize = (0..2).map(|t| unpack(r["marks"][t]["t"].as_str().unwrap()).len()).sum();
        assert_eq!(packed, marks);
    }
    // What changed before each round: the build's size, then the lines changed and the side's own note.
    let c1 = &rounds[0]["changes"][0];
    assert!(c1["lines"].as_u64().unwrap() > 10, "{c1}");
    let c2 = &rounds[1]["changes"][0];
    assert!(c2["plus"].is_u64() && c2["minus"].is_u64(), "{c2}");
    assert!(c2["note"].as_str().unwrap().contains("Round 1"), "{c2}");
    assert!(rounds[1]["changes"][1].is_null(), "a house bot never changes");
    assert_eq!(d["sides"][1]["name"], common::top_bot());
    assert_eq!(d["sides"][0]["how"], "stand-in lane (no model)");
}

#[test]
fn the_season_page_lists_the_matches_with_the_table_and_the_chart() {
    let (a, b) = matches();
    let (config, views, _) = settings("season");
    run(&["season", a.to_str().unwrap(), b.to_str().unwrap(), "--ratings", repo().join("viewer/example-ratings.json").to_str().unwrap(), "--title", "bb1 · test"], &config);
    let page = std::fs::read_to_string(views.join("season.html")).unwrap();
    for want in ["standin-vs-house.html", "refused.html", "Rating (95%)", "Points per $", "made-up numbers", "<svg", "class=\"pt on\"", "0 of 1 <span class=\"t3\">(refused)", "bb1 · test"] {
        assert!(page.contains(want), "the season page has no {want:?}");
    }
    for bad in ["http://", "https://", "<script", "<link", "<img"] {
        assert!(!page.contains(bad), "the season page holds {bad:?}");
    }
    // stand-in ok: $0.20 a side (its test price), made-up rating 310 -> 1,550 points per dollar.
    assert!(page.contains("$0.20") && page.contains("1,550"), "points per dollar");
    // Without ratings the rating columns are empty and there is no chart.
    run(&["season", a.to_str().unwrap(), "--name", "bare.html"], &config);
    let bare = std::fs::read_to_string(views.join("bare.html")).unwrap();
    assert!(bare.contains("No ratings file") && !bare.contains("<svg"));
}

#[test]
fn lines_changed_counts_like_a_diff() {
    assert_eq!(lines_changed("a\nb\nc\nd\n", "a\nc\nd\ne\nf\n"), (2, 1));
    assert_eq!(lines_changed("x\n", "y\n"), (1, 1));
}
