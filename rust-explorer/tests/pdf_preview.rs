#![cfg(windows)]

use rust_explorer::pdf::render_page;
use std::path::Path;

/// Two pages of 200 x 100 points: the first is red, the second has a blue lower half.
fn two_pages() -> String {
    let page = |fill: &str, content: u32| {
        (
            format!("<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Contents {content} 0 R>>"),
            format!("<</Length {}>>stream\n{fill}\nendstream", fill.len()),
        )
    };
    let (first, red) = page("1 0 0 rg 0 0 200 100 re f", 5);
    let (second, blue) = page("0 0 1 rg 0 0 200 50 re f", 6);
    let pages = "<</Type/Pages/Kids[3 0 R 4 0 R]/Count 2>>".to_string();
    let objects = ["<</Type/Catalog/Pages 2 0 R>>".to_string(), pages, first, second, red, blue];

    let mut pdf = "%PDF-1.4\n".to_string();
    let mut offsets = String::new();
    for (i, object) in objects.iter().enumerate() {
        offsets += &format!("{:010} 00000 n \n", pdf.len());
        pdf += &format!("{} 0 obj\n{object}\nendobj\n", i + 1);
    }
    let table = pdf.len();
    pdf + &format!("xref\n0 7\n0000000000 65535 f \n{offsets}trailer<</Size 7/Root 1 0 R>>\nstartxref\n{table}\n%%EOF")
}

#[test]
fn pages_are_drawn_one_at_a_time() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("pdf \u{0E44}\u{0E17}\u{0E22}");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("two.pdf").to_string_lossy().into_owned();
    std::fs::write(&file, two_pages()).unwrap();

    let (first, pages) = render_page(&file, 0).expect("first page");
    assert_eq!(pages, 2);
    assert_eq!(first.width, first.height * 2);
    let pixel = |image: &rust_explorer::model::IconPixels, part_down: f32| {
        let row = (image.height as f32 * part_down) as usize;
        let at = (row * image.width as usize + image.width as usize / 2) * 4;
        image.bgra[at..at + 4].to_vec()
    };
    assert_eq!(pixel(&first, 0.25), [0, 0, 255, 255]);

    let (second, _) = render_page(&file, 1).expect("second page");
    assert_eq!(pixel(&second, 0.25), [255, 255, 255, 255]);
    assert_eq!(pixel(&second, 0.75), [255, 0, 0, 255]);
    assert!(render_page(&file, 2).is_none());

    let broken = dir.join("broken.pdf").to_string_lossy().into_owned();
    std::fs::write(&broken, "not a PDF").unwrap();
    assert!(render_page(&broken, 0).is_none());
}
