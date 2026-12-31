#![cfg(windows)]

use rust_explorer::office::win::read_text;
use std::path::Path;
use std::process::Command;

/// Packs `parts` in this order, because programs do not agree on one.
fn office_file(name: &str, parts: &[(&str, &str)]) -> String {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("office \u{0E44}\u{0E17}\u{0E22} {name}"));
    let _ = std::fs::remove_dir_all(&dir);
    for (part, xml) in parts {
        std::fs::create_dir_all(dir.join(part).parent().unwrap()).unwrap();
        std::fs::write(dir.join(part), xml).unwrap();
    }
    let file = dir.join(name).to_string_lossy().into_owned();
    let mut pack = Command::new(r"C:\Windows\System32\tar.exe");
    pack.args(["-c", "--format", "zip", "-f", &file, "-C"]).arg(&dir);
    pack.args(parts.iter().map(|(part, _)| part));
    assert!(pack.status().unwrap().success());
    file
}

#[test]
fn a_sheet_finds_its_text_wherever_it_is_stored() {
    let file = office_file(
        "sheet.xlsx",
        &[
            ("xl/worksheets/sheet1.xml", r#"<worksheet><row><c t="s"><v>0</v></c><c><v>7</v></c></row></worksheet>"#),
            ("xl/sharedStrings.xml", "<sst><si><t>Price</t></si></sst>"),
        ],
    );
    assert_eq!(read_text(&file, "xlsx").unwrap(), "Price  |  7\n");
}

#[test]
fn slides_come_in_order() {
    let slide = |n: u32| format!("<?xml version=\"1.0\"?><p:sld xmlns:p=\"x\"><a:p><a:r><a:t>Slide {n}</a:t></a:r></a:p></p:sld>");
    let file = office_file(
        "slides.pptx",
        &[
            ("ppt/slides/slide10.xml", &slide(10)),
            ("ppt/slides/slide2.xml", &slide(2)),
            ("ppt/slides/slide1.xml", &slide(1)),
        ],
    );
    let text = read_text(&file, "pptx").unwrap();
    assert_eq!(text, "--- 1 ---\nSlide 1\n\n--- 2 ---\nSlide 2\n\n--- 3 ---\nSlide 10\n");
}

#[test]
fn slides_follow_the_order_of_the_presentation() {
    let slide = |text: &str| format!("<p:sld><a:p><a:r><a:t>{text}</a:t></a:r></a:p></p:sld>");
    let relation = |id: &str, n: u32| format!(r#"<Relationship Target="slides/slide{n}.xml" Id="{id}"/>"#);
    let file = office_file(
        "moved.pptx",
        &[
            ("ppt/slides/slide1.xml", &slide("Last")),
            ("ppt/slides/slide2.xml", &slide("First")),
            ("ppt/slides/slide3.xml", &slide("Deleted")),
            ("ppt/_rels/presentation.xml.rels", &format!("<Relationships>{}{}</Relationships>", relation("rId7", 1), relation("rId8", 2))),
            ("ppt/presentation.xml", r#"<p:presentation><p:sldIdLst><p:sldId id="257" r:id="rId8"/><p:sldId id="256" r:id="rId7"/></p:sldIdLst></p:presentation>"#),
        ],
    );
    assert_eq!(read_text(&file, "pptx").unwrap(), "--- 1 ---\nFirst\n\n--- 2 ---\nLast\n");
}

#[test]
fn a_damaged_file_has_no_text() {
    let file = office_file("letter.docx", &[("other.xml", "<w:t>x</w:t>")]);
    assert_eq!(read_text(&file, "docx"), None);
    std::fs::write(&file, "not a document").unwrap();
    assert_eq!(read_text(&file, "docx"), None);
}
