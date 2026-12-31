//! Reads the plain text of Word, Excel and PowerPoint files for the preview.

const SHEET_GAP: &str = "  |  ";

/// Which parts of the file hold the text, for `text_of`.
pub fn parts(extension: &str) -> Option<&'static [&'static str]> {
    match extension {
        "docx" | "docm" => Some(&["word/document.xml"]),
        "pptx" | "pptm" => Some(&["ppt/slides/slide*.xml"]),
        "xlsx" | "xlsm" => Some(&["xl/sharedStrings.xml", "xl/worksheets/sheet1.xml"]),
        _ => None,
    }
}

enum Piece<'a> {
    /// Name without its prefix, and the attributes.
    Open(&'a str, &'a str),
    Close(&'a str),
    Text(&'a str),
}

fn pieces(xml: &str) -> impl Iterator<Item = Piece<'_>> {
    let mut rest = xml;
    let mut closing = None;
    std::iter::from_fn(move || {
        if let Some(name) = closing.take() {
            return Some(Piece::Close(name));
        }
        if rest.is_empty() {
            return None;
        }
        let Some(tag) = rest.strip_prefix('<') else {
            let (text, after) = rest.split_at(rest.find('<').unwrap_or(rest.len()));
            rest = after;
            return Some(Piece::Text(text));
        };
        let (tag, after) = tag.split_once('>').unwrap_or((tag, ""));
        rest = after;
        let local = |tag: &'_ str| tag.find(':').map_or(0, |i| i + 1);
        if let Some(name) = tag.strip_prefix('/') {
            return Some(Piece::Close(&name[local(name)..]));
        }
        let is_empty = tag.ends_with('/');
        let tag = tag.trim_end_matches('/');
        let end = tag.find(char::is_whitespace).unwrap_or(tag.len());
        let (name, attributes) = tag.split_at(end);
        let name = &name[local(name)..];
        closing = is_empty.then_some(name);
        Some(Piece::Open(name, attributes))
    })
}

fn attribute<'a>(attributes: &'a str, name: &str) -> Option<&'a str> {
    let value = attributes.split_once(&format!(" {name}=\""))?.1;
    value.split_once('"').map(|(value, _)| value)
}

fn unescape(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('&') {
        out.push_str(before);
        let (code, after) = after.split_once(';').unwrap_or((after, ""));
        let number = code.strip_prefix('#').and_then(|n| match n.strip_prefix('x') {
            Some(hex) => u32::from_str_radix(hex, 16).ok(),
            None => n.parse().ok(),
        });
        match code {
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "amp" => out.push('&'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            _ => out.extend(number.and_then(char::from_u32)),
        }
        rest = after;
    }
    out + rest
}

/// File names of the slides in the order in which they are shown.
fn slide_order<'a>(presentation: &str, relations: &'a str) -> Vec<&'a str> {
    let files: Vec<_> = pieces(relations)
        .filter_map(|piece| match piece {
            Piece::Open("Relationship", attributes) => {
                let target = attribute(attributes, "Target")?;
                Some((attribute(attributes, "Id")?, file_name(target)))
            }
            _ => None,
        })
        .collect();
    let ids = pieces(presentation).filter_map(|piece| match piece {
        Piece::Open("sldId", attributes) => attribute(attributes, "r:id"),
        _ => None,
    });
    ids.filter_map(|id| files.iter().find(|(known, _)| *known == id).map(|(_, name)| *name)).collect()
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Puts slides in `order`, or by the number in their file names if that is not known. `names` are
/// their files in the stored order.
fn in_order(xml: &str, names: &str, order: &[&str]) -> String {
    let starts: Vec<usize> = xml.match_indices("<p:sld").map(|(at, _)| at).filter(|at| {
        xml[at + "<p:sld".len()..].starts_with([' ', '>', '\r', '\n'])
    }).collect();
    let ends = starts.iter().skip(1).copied().chain([xml.len()]);
    let slides = starts.iter().zip(ends).map(|(&start, end)| &xml[start..end]);
    let number = |name: &str| -> u32 {
        name.chars().filter(char::is_ascii_digit).collect::<String>().parse().unwrap_or(0)
    };
    let mut named: Vec<_> = names.lines().map(file_name).zip(slides).collect();
    if order.is_empty() {
        named.sort_by_key(|(name, _)| number(name));
        return named.into_iter().map(|(_, slide)| slide).collect();
    }
    let slide = |name: &&str| named.iter().find(|(known, _)| known == name).map(|(_, slide)| *slide);
    order.iter().filter_map(slide).collect()
}

/// The text of a Word document or of PowerPoint slides.
fn paragraphs(xml: &str) -> String {
    let mut out = String::new();
    let mut in_text = false;
    // Paragraph settings list tab stops with the same name as a typed tab.
    let mut in_run = false;
    let mut slide = 0;
    for piece in pieces(xml) {
        match piece {
            Piece::Open("t", _) => in_text = true,
            Piece::Close("t") => in_text = false,
            Piece::Open("r", _) => in_run = true,
            Piece::Close("r") => in_run = false,
            Piece::Open("tab", _) if in_run => out.push('\t'),
            Piece::Open("br", _) | Piece::Close("p") => out.push('\n'),
            Piece::Open("sld", _) => {
                slide += 1;
                out.push_str(&format!("{}--- {slide} ---\n", if slide > 1 { "\n" } else { "" }));
            }
            Piece::Text(text) if in_text => out.push_str(&unescape(text)),
            _ => {}
        }
    }
    out
}

/// Column number of a cell such as `C5`, from 0.
fn column(cell: &str) -> usize {
    let letters = cell.bytes().take_while(u8::is_ascii_uppercase);
    letters.fold(0, |n, c| n * 26 + usize::from(c - b'A') + 1).saturating_sub(1)
}

/// The first sheet of a workbook. Dates come out as the numbers Excel stores.
fn sheet(xml: &str) -> String {
    let mut out = String::new();
    let mut shared: Vec<String> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let (mut is_shared, mut in_value) = (false, false);
    let mut value = String::new();
    let mut at = 0;
    for piece in pieces(xml) {
        match piece {
            Piece::Close("si") => shared.push(std::mem::take(&mut value)),
            Piece::Open("c", attributes) => {
                is_shared = attribute(attributes, "t") == Some("s");
                at = attribute(attributes, "r").map_or(row.len(), column);
                value.clear();
            }
            Piece::Close("c") => {
                let text = match value.parse::<usize>() {
                    Ok(i) if is_shared => shared.get(i).cloned().unwrap_or_default(),
                    _ => std::mem::take(&mut value),
                };
                // Far to the right is of no use in a preview.
                if at < 64 {
                    row.resize(row.len().max(at + 1), String::new());
                    row[at] = text.replace('\n', " ");
                }
            }
            Piece::Close("row") => {
                out.push_str(row.join(SHEET_GAP).trim_end());
                out.push('\n');
                row.clear();
            }
            Piece::Open("t" | "v", _) => in_value = true,
            Piece::Close("t" | "v") => in_value = false,
            Piece::Text(text) if in_value => value.push_str(&unescape(text)),
            _ => {}
        }
    }
    out
}

/// The text in `parts`, which are given one after the other.
pub fn text_of(extension: &str, xml: &str) -> String {
    match extension {
        "xlsx" | "xlsm" => sheet(xml),
        _ => paragraphs(xml),
    }
}

#[cfg(windows)]
pub mod win {
    use std::io::Read;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const MOST_BYTES: u64 = 8 * 1024 * 1024;

    /// What `tar` prints, up to `MOST_BYTES`.
    fn unpack(args: &[&str]) -> Option<String> {
        let mut tar = Command::new(crate::archive::win::tar_executable())
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut out = Vec::new();
        let read = tar.stdout.take()?.take(MOST_BYTES).read_to_end(&mut out);
        let _ = tar.kill();
        let _ = tar.wait();
        read.ok()?;
        Some(String::from_utf8_lossy(&out).into_owned())
    }

    pub fn read_text(path: &str, extension: &str) -> Option<String> {
        let mut xml = String::new();
        // One at a time: `tar` prints them in the order in which they are stored.
        for part in super::parts(extension)? {
            let mut found = unpack(&["-x", "-O", "-f", path, part])?;
            if part.contains('*') {
                let names = unpack(&["-t", "-f", path, part])?;
                let presentation = unpack(&["-x", "-O", "-f", path, "ppt/presentation.xml"])?;
                let relations = unpack(&["-x", "-O", "-f", path, "ppt/_rels/presentation.xml.rels"])?;
                found = super::in_order(&found, &names, &super::slide_order(&presentation, &relations));
            }
            xml += &found;
        }
        let text = super::text_of(extension, &xml);
        (!text.trim().is_empty()).then_some(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_paragraphs_become_lines() {
        let xml = r#"<?xml version="1.0"?><w:document><w:body><w:p><w:pPr><w:tabs><w:tab w:val="left"/></w:tabs></w:pPr><w:r><w:t>Tom &amp; </w:t></w:r><w:r><w:t xml:space="preserve">&#3585;</w:t><w:tab/><w:t>B</w:t></w:r></w:p><w:p/><w:p><w:r><w:instrText>PAGE</w:instrText><w:t>End</w:t></w:r></w:p></w:body></w:document>"#;
        assert_eq!(text_of("docx", xml), "Tom & \u{0E01}\tB\n\nEnd\n");
    }

    #[test]
    fn slides_are_numbered() {
        let slide = |text: &str| format!("<?xml?><p:sld><a:p><a:r><a:t>{text}</a:t></a:r></a:p></p:sld>");
        let xml = slide("One") + &slide("Two");
        assert_eq!(text_of("pptx", &xml), "--- 1 ---\nOne\n\n--- 2 ---\nTwo\n");
    }

    #[test]
    fn sheet_rows_keep_their_columns() {
        let xml = r#"<sst><si><t>Name</t></si><si><r><t>To</t></r><r><t>tal</t></r></si></sst><worksheet><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="C1" t="s"><v>1</v></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>x</t></is></c><c r="B2"/><c r="C2"><v>4.5</v></c></row></sheetData></worksheet>"#;
        assert_eq!(text_of("xlsx", xml), "Name  |    |  Total\nx  |    |  4.5\n");
    }

    #[test]
    fn broken_files_do_not_stop_the_preview() {
        assert_eq!(text_of("docx", "<w:t>a&b"), "a");
        assert_eq!(text_of("xlsx", "<row><c r=\"A1\" t=\"s\"><v>9</v></c></row><"), "\n");
        assert_eq!((column("A1"), column("AB12"), column("")), (0, 27, 0));
    }
}
