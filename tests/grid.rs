//! `ohand grid`, as real commands against a pretend iPhone.

mod common;

use std::{process::Output, time::Duration};

use common::{BANK, Fake, Folder, keep, run, screen, text};
use orchardhand::control::{
    Front, Touch,
    tree::{Orientation, RawElement, RawTree},
};

const LONG: Duration = Duration::from_secs(600);

struct Setup {
    folder: Folder,
    phone: Fake,
    picture: String,
}

impl Setup {
    async fn new() -> Self {
        let (folder, phone) = (Folder::new(), Fake::new());
        phone.at().picture = screen(90);
        keep(&folder, &phone, LONG).await;
        let picture = folder.0.join("now.png").to_str().unwrap().to_owned();
        Self {
            folder,
            phone,
            picture,
        }
    }

    async fn run(&self, line: &str) -> Output {
        let words = line.split(' ').map(|word| match word {
            "FILE" => &self.picture,
            word => word,
        });
        run(&self.folder, &words.collect::<Vec<_>>()).await
    }

    async fn sends(&self, line: &str) -> String {
        let out = self.run(line).await;
        assert_eq!(out.status.code(), Some(0), "{line}: {}", text(&out.stdout));
        text(&out.stdout)
    }

    /// Nothing reaches the iPhone, for this reason.
    async fn refuses(&self, line: &str, code: &str) -> String {
        let before = self.phone.taps();
        let out = self.run(line).await;
        let said = text(&out.stdout);
        assert_eq!(out.status.code(), Some(3), "{line}: {said}");
        assert!(said.contains(&format!("  {code}: ")), "{line}: {said}");
        assert_eq!(self.phone.taps(), before, "{line}");
        said
    }

    /// Where fingers came down and went up.
    fn ends(&self) -> Vec<(f64, f64)> {
        let phone = self.phone.at();
        let ends = phone.touches.iter().filter_map(|touch| match touch {
            Touch::Down(at) | Touch::Up(at) => Some((at.x(), at.y())),
            _ => None,
        });
        ends.collect()
    }
}

fn is_near(found: &[(f64, f64)], wanted: &[(f64, f64)]) -> bool {
    let near = |(a, b): (&(f64, f64), &(f64, f64))| (a.0 - b.0).hypot(a.1 - b.1) < 0.001;
    found.len() == wanted.len() && found.iter().zip(wanted).all(near)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cell_is_tapped_in_its_middle_and_the_result_has_the_same_grid() {
    let on = Setup::new().await;
    let said = on.sends("grid screen --image FILE --size 10").await;
    assert!(said.contains("  grid: 10 x 22"), "{said}");
    let first = std::fs::read(&on.picture).unwrap();
    assert_ne!(first, screen(90), "it shows a grid");

    let said = on.sends("grid tap C5 --image FILE").await;
    assert!(said.contains("  grid: 10 x 22"), "{said}");
    let middle = (2.5 / 10.0, 4.5 / 22.0);
    assert!(is_near(&on.ends(), &[middle, middle]), "{:?}", on.ends());
    assert_eq!(std::fs::read(&on.picture).unwrap(), first);

    // The result counts as the next picture. Its lines are not taken for a change of
    // the screen when the second of these compares it.
    on.phone.at().touches.clear();
    on.sends("grid tap C5.1 --size 10").await;
    on.sends("grid tap C5.9").await;
    let (left, top) = ((2.0 + 0.5 / 3.0) / 10.0, (4.0 + 0.5 / 3.0) / 22.0);
    let (right, bottom) = ((2.0 + 2.5 / 3.0) / 10.0, (4.0 + 2.5 / 3.0) / 22.0);
    let wanted = [(left, top), (left, top), (right, bottom), (right, bottom)];
    assert!(is_near(&on.ends(), &wanted), "{:?}", on.ends());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_swipe_goes_from_cell_to_cell() {
    let on = Setup::new().await;
    on.sends("grid screen --image FILE").await;
    let out = on.sends("grid swipe H28 H8 --time 0.2 --json").await;
    let said: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(said["grid"], serde_json::json!({"columns": 16, "rows": 35}));
    let x = 7.5 / 16.0;
    assert!(
        is_near(&on.ends(), &[(x, 27.5 / 35.0), (x, 7.5 / 35.0)]),
        "{:?}",
        on.ends()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cell_counts_only_in_the_last_picture_with_a_grid() {
    let on = Setup::new().await;
    let said = on.refuses("grid tap H12", "no_grid").await;
    assert!(said.contains("Next: Run `ohand grid screen"), "{said}");
    on.sends("screen --image FILE").await;
    on.refuses("grid tap H12", "no_grid").await;

    on.sends("grid screen --image FILE").await;
    on.refuses("grid tap H12 --size 24", "no_grid").await;
    on.refuses("grid tap H12 --capture another-1", "no_grid")
        .await;
    on.refuses("grid tap Q1", "invalid").await;
    on.refuses("grid swipe A1 A36", "invalid").await;
    on.refuses("grid swipe H28 H8 --hold 99", "invalid").await;
    on.refuses("grid tap H12 --hold 99", "invalid").await;

    // A picture without a grid came after it.
    on.sends("screen --image FILE").await;
    let said = on.refuses("grid tap H12", "old_capture").await;
    assert!(said.contains("Next: Run `ohand grid screen"), "{said}");
    on.refuses("grid swipe H12 H2", "old_capture").await;

    // Another screen than the one with the grid.
    on.sends("grid screen --image FILE").await;
    on.sends("grid tap H12").await;
    on.phone.at().picture = screen(200);
    on.refuses("grid tap H12", "screen_changed").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_rules_of_the_owner_count_for_cells_too() {
    let on = Setup::new().await;
    on.sends("grid screen --image FILE").await;
    on.phone.at().front = Front::App(BANK.into());
    let out = on.run("grid tap H12").await;
    assert_eq!(out.status.code(), Some(3), "{}", text(&out.stdout));
    let out = on.run("grid screen --image FILE").await;
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stdout).contains("  protected: "));
    assert!(!std::path::Path::new(&on.picture).exists());
    assert_eq!(on.phone.taps(), 0);

    let on = Setup::new().await;
    on.sends("grid screen --image FILE").await;
    on.folder.rules(true);
    on.refuses("grid tap H12", "taken_over").await;
    on.refuses("grid swipe H12 H2", "taken_over").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn without_its_grid_no_picture_is_handed_out() {
    let on = Setup::new().await;
    on.sends("grid screen --image FILE").await;
    on.phone.at().picture = common::PNG.to_vec();
    let out = on.run("grid tap H12 --image FILE").await;
    let said = text(&out.stdout);
    // It went out, and nobody should repeat it.
    assert_eq!(out.status.code(), Some(0), "{said}");
    assert!(
        said.starts_with("sent") && said.contains("  no_picture: "),
        "{said}"
    );
    assert!(!said.contains("capture:"), "{said}");
    assert!(!std::path::Path::new(&on.picture).exists());

    let out = on.run("grid screen --image FILE").await;
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stdout));
    on.refuses("grid tap H12", "old_capture").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_swipe_stays_in_the_zone_of_the_app_in_front() {
    let on = Setup::new().await;
    let no_zone = on.run("zone set feed B6:O30").await;
    assert!(!no_zone.status.success());
    on.sends("grid screen --image FILE --size 10").await;
    on.sends("zone set feed C5:F16").await;
    on.sends("swipe up --in feed").await;
    let (left, right) = (2.0 / 10.0, 6.0 / 10.0);
    let (top, bottom) = (4.0 / 22.0, 16.0 / 22.0);
    let ends = on.ends();
    let [(x, from), (same, to)] = ends[..] else {
        panic!("{ends:?}");
    };
    assert!(
        (x - (left + right) / 2.0).abs() < 0.001 && x == same,
        "{ends:?}"
    );
    assert!(top < to && to < from && from < bottom, "{ends:?}");
    on.phone.at().touches.clear();
    on.sends("screen --image FILE").await;
    on.sends("swipe down --in feed").await;
    assert!(
        is_near(&on.ends(), &[(x, to), (x, from)]),
        "{:?}",
        on.ends()
    );

    // Another app has none.
    on.phone.at().front = Front::App("com.example.other".into());
    on.sends("screen --image FILE").await;
    on.refuses("swipe up --in feed", "wrong_app").await;
    // Its own can have the same name.
    on.sends("grid screen --image FILE --size 10").await;
    on.sends("zone set feed A1:J2").await;
    on.refuses("swipe up --in feed", "invalid").await;
    let list = on.sends("zone list").await;
    assert_eq!(list.lines().count(), 2, "{list}");
    assert!(
        list.contains("feed  com.example.other  0-100% across, 0-9% down"),
        "{list}"
    );
    on.sends("zone remove feed --app com.example.other").await;
    assert_eq!(on.sends("zone list").await.lines().count(), 1);

    for bad in [
        "zone set feed C5",
        "zone set feed C5:Z9",
        "zone set feed C5:F16 --size 16",
        "swipe up --in other",
        "swipe 0.5 0.7 0.5 0.3 --in feed",
        "swipe up --in feed --time 1",
    ] {
        let before = on.phone.taps();
        assert!(!on.run(bad).await.status.success(), "{bad}");
        assert_eq!(on.phone.taps(), before, "{bad}");
    }
    // The Home Screen is no app.
    on.phone.at().front = Front::Home;
    on.sends("grid screen --image FILE").await;
    assert!(!on.run("zone set feed C5:F16").await.status.success());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_swipe_in_a_zone_needs_a_picture_and_the_rules() {
    let on = Setup::new().await;
    on.sends("grid screen --image FILE").await;
    on.sends("zone set feed B6:O30").await;
    on.sends("swipe up --in feed").await;
    on.refuses("swipe up --in feed", "no_capture").await;
    on.sends("screen --image FILE").await;
    on.folder.rules(true);
    on.refuses("swipe up --in feed", "taken_over").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_touches_a_part_that_is_off_limits() {
    let on = Setup::new().await;
    let button = |name: &str, y: f64| RawElement {
        name: Some(name.into()),
        frame: Some([175.0, y, 40.0, 40.0]),
        traits: Some(1),
        ..RawElement::default()
    };
    on.phone.at().tree = Some(RawTree {
        size: Some((390.0, 800.0)),
        orientation: Some(Orientation::Portrait),
        app_name: Some("Shop".into()),
        elements: vec![button("More", 180.0), button("Red", 580.0)],
        has_ended: true,
        ..RawTree::default()
    });
    on.sends("grid screen --image FILE --size 10").await;
    // Between 64% and 82% of the way down.
    on.sends("zone set buy A15:J18 --off-limits").await;
    on.sends("point set shop.red --name Red").await;
    on.sends("point set shop.more --name More").await;
    let list = on.sends("zone list").await;
    assert!(list.trim_end().ends_with(", off limits"), "{list}");
    let look = "grid screen --image FILE --size 10";
    for line in [
        "tap 0.5 0.75",
        "tap 0.5 0.75 --double",
        "tap 0.5 0.75 --hold 1",
        "grid tap E16",
        "grid tap E16 --double",
        "grid swipe E20 E10",
        "swipe 0.5 0.9 0.5 0.3",
        // Quick enough that it is never sent from a point inside.
        "swipe 0.5 0.95 0.5 0.05 --time 0.05",
        "swipe 0.5 0.9 0.5 0.3 --time 2 --hold 1",
        "swipe 0.1 0.9 0.9 0.6",
        "swipe up",
        "swipe up --in buy",
        "tap --name Red",
        "tap @shop.red",
        "tap @shop.more+(0,0.5)",
    ] {
        on.sends(look).await;
        on.refuses(line, "off_limits").await;
    }
    // Everything else still works.
    for line in [
        "tap 0.5 0.5",
        "swipe 0.5 0.6 0.5 0.3",
        "tap --name More",
        "tap @shop.more",
        "tap @shop.more+(0,0.2)",
    ] {
        on.sends(look).await;
        on.sends(line).await;
    }
    // A run stops there.
    let steps = on.folder.0.join("steps.txt");
    for lines in [
        "tap 0.5 0.2\ntap 0.5 0.75\ntap 0.5 0.3\n",
        "tap @shop.more\ntap @shop.red\ntap @shop.more\n",
    ] {
        std::fs::write(&steps, lines).unwrap();
        on.sends(look).await;
        let before = on.phone.taps();
        let out = run(&on.folder, &["run", steps.to_str().unwrap(), "--json"]).await;
        let said: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(said["reason"]["code"], "off_limits", "{said}");
        assert_eq!((&said["done"], on.phone.taps()), (&1.into(), before + 1));
    }
    // Nobody at a terminal says that it may go.
    for line in ["zone remove buy", "zone set buy A1:B2"] {
        assert!(!on.run(line).await.status.success(), "{line}");
    }
    on.sends(look).await;
    on.refuses("tap 0.5 0.75", "off_limits").await;
    // It belongs to one app.
    on.phone.at().front = Front::App("com.example.other".into());
    on.sends(look).await;
    on.sends("tap 0.5 0.75").await;
    // Whether something is off limits is not known then.
    std::fs::write(on.folder.0.join("zones.json"), "{").unwrap();
    on.sends(look).await;
    on.refuses("tap 0.5 0.5", "refused").await;
    on.phone.at().front = Front::Home;
    on.sends("screen --image FILE").await;
    on.refuses("tap 0.5 0.5", "refused").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tap_by_name_can_be_limited_to_a_zone() {
    const OTHER: &str = "com.example.other";
    let on = Setup::new().await;
    let button = |name: &str, y: f64| RawElement {
        name: Some(name.into()),
        frame: Some([175.0, y, 40.0, 40.0]),
        traits: Some(1),
        ..RawElement::default()
    };
    let page = |elements| RawTree {
        size: Some((390.0, 800.0)),
        orientation: Some(Orientation::Portrait),
        app_name: Some("Shop".into()),
        elements,
        has_ended: true,
        ..RawTree::default()
    };
    let (top, low) = (button("Open", 180.0), button("Close", 580.0));
    on.phone.at().tree = Some(page(vec![top.clone(), low.clone()]));
    on.sends("grid screen --image FILE --size 10").await;
    // Between 64% and 82% of the way down.
    on.sends("zone set feed A15:J18").await;
    on.sends("point set shop.open --name Open").await;
    on.sends("point set shop.close --name Close").await;

    for line in ["tap --name Close --in feed", "tap @shop.close --in feed"] {
        on.sends(line).await;
        assert_eq!(on.ends().last(), Some(&(0.5, 0.75)), "{line}");
    }
    for line in ["tap --name Open --in feed", "tap @shop.open --in feed"] {
        on.refuses(line, "outside_zone").await;
    }
    // It does not choose one of several.
    on.phone.at().tree = Some(page(vec![top.clone(), button("Open", 580.0)]));
    on.refuses("tap --name Open --in feed", "ambiguous").await;
    on.sends("tap --name Open --number 2 --in feed").await;
    on.refuses("tap --name Open --number 1 --in feed", "outside_zone")
        .await;
    on.phone.at().tree = Some(page(vec![top, low]));

    // The same in a run, which stops there.
    let file = on.folder.0.join("steps.txt");
    let steps = async |lines: &str| {
        std::fs::write(&file, lines).unwrap();
        run(&on.folder, &["run", file.to_str().unwrap(), "--json"]).await
    };
    for name in ["--name Open", "@shop.open"] {
        let before = on.phone.taps();
        let lines = format!("tap --name Close --in feed\ntap {name} --in feed\ntap --name Close");
        let out = steps(&lines).await;
        let said: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(said["reason"]["code"], "outside_zone", "{said}");
        assert_eq!((&said["done"], on.phone.taps()), (&1.into(), before + 1));
    }

    // What makes no sense is refused before anything is asked.
    let before = on.phone.taps();
    for bad in [
        "tap 0.5 0.75 --in feed",
        "tap @screen.center --in feed",
        "tap @shop.close+(0,0.01) --in feed",
        "tap --name Close --in other",
    ] {
        assert!(!on.run(bad).await.status.success(), "{bad}");
        assert!(!steps(bad).await.status.success(), "{bad}");
    }
    assert_eq!(on.phone.taps(), before);

    // It belongs to one app.
    on.phone.at().front = Front::App(OTHER.into());
    on.refuses("tap --name Close --in feed", "wrong_app").await;
    let out = steps("tap --name Close --in feed").await;
    let said: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(said["reason"]["code"], "wrong_app", "{said}");
    assert_eq!(on.phone.taps(), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_landscape_grid_follows_the_picture_and_expires_on_a_half_turn() {
    use Orientation::{LandscapeLeft, LandscapeRight};
    let (a, b) = ((0.3, 0.75), (0.7, 0.25));
    for (way, other, ends) in [
        (LandscapeLeft, LandscapeRight, [a, b]),
        (LandscapeRight, LandscapeLeft, [b, a]),
    ] {
        let on = Setup::new().await;
        on.phone.at().tree = Some(RawTree {
            size: Some((844.0, 390.0)),
            orientation: Some(way),
            app_name: Some("Notes".into()),
            has_ended: true,
            ..RawTree::default()
        });
        let look = "grid screen --image FILE --size 10";
        let said = on.sends(look).await;
        assert!(said.contains("  grid: 10 x 5"), "{said}");
        on.sends("grid swipe C2 H4 --time 0.2 --hold 0.1").await;
        assert!(is_near(&on.ends(), &ends), "{:?}", on.ends());
        on.sends(look).await;
        on.phone.at().tree.as_mut().unwrap().orientation = Some(other);
        on.refuses("grid tap C2", "screen_turned").await;
    }
}
