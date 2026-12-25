//! `ohand grid`, as real commands against a pretend iPhone.

mod common;

use std::{process::Output, time::Duration};

use common::{BANK, Fake, Folder, keep, run, text};
use orchardhand::control::{Front, Touch};

const LONG: Duration = Duration::from_secs(600);

/// A gray screen that can be read as a picture.
fn screen(gray: u8) -> Vec<u8> {
    let (width, height) = (600, 1300);
    let mut png = Vec::new();
    let mut encoder = png::Encoder::new(&mut png, width, height);
    encoder.set_color(png::ColorType::Grayscale);
    let mut writer = encoder.write_header().unwrap();
    let data = vec![gray; (width * height) as usize];
    writer.write_image_data(&data).unwrap();
    writer.finish().unwrap();
    png
}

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
