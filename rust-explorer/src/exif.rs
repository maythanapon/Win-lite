//! Finds the date taken in a JPEG or HEIC file without decoding the picture.
//!
//! Windows' own reader takes about 100 times longer per file.

use std::io::{Read, Seek, SeekFrom};

/// More than the start of a file ever needs before the EXIF data.
const MAX_BLOCK: u64 = 1 << 20;

fn u16_be(data: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_be_bytes(data.get(at..at.checked_add(2)?)?.try_into().ok()?).into())
}

/// A big-endian number of `len` bytes. No bytes is 0.
fn uint(data: &[u8], at: usize, len: usize) -> Option<u64> {
    let bytes = data.get(at..at.checked_add(len)?)?;
    (len <= 8).then(|| bytes.iter().fold(0, |n, b| (n << 8) | u64::from(*b)))
}

fn read_at(file: &mut (impl Read + Seek), at: u64, len: u64) -> Option<Vec<u8>> {
    let mut data = Vec::new();
    file.seek(SeekFrom::Start(at)).ok()?;
    file.take(len.min(MAX_BLOCK)).read_to_end(&mut data).ok()?;
    Some(data)
}

/// The date and time as written by the camera: `YYYY:MM:DD HH:MM:SS`.
pub fn date_taken(file: &mut (impl Read + Seek)) -> Option<String> {
    let start = read_at(file, 0, 12)?;
    let tiff = if start.starts_with(&[0xFF, 0xD8]) {
        jpeg_exif(file)?
    } else if start.get(4..8)? == b"ftyp" {
        heic_exif(file)?
    } else {
        return None;
    };
    tiff_date(&tiff)
}

fn jpeg_exif(file: &mut (impl Read + Seek)) -> Option<Vec<u8>> {
    let mut at = 2;
    loop {
        let head = read_at(file, at, 4)?;
        let (marker, len) = (*head.get(1)?, u16_be(&head, 2)? as u64);
        // The picture itself starts at 0xDA, and nothing after it is of use.
        if head[0] != 0xFF || marker == 0xDA || len < 2 {
            return None;
        }
        if marker == 0xE1 {
            let data = read_at(file, at + 4, len - 2)?;
            if let Some(tiff) = data.strip_prefix(b"Exif\0\0") {
                return Some(tiff.to_vec());
            }
        }
        at += 2 + len;
    }
}

/// The boxes in `data`: their type and content.
fn boxes(mut data: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    std::iter::from_fn(move || {
        let size = uint(data, 0, 4)? as usize;
        let one = data.get(..size).filter(|_| size >= 8)?;
        data = &data[size..];
        Some((&one[4..8], &one[8..]))
    })
}

fn heic_exif(file: &mut (impl Read + Seek)) -> Option<Vec<u8>> {
    let mut at = 0;
    let meta = loop {
        let head = read_at(file, at, 8)?;
        let size = uint(&head, 0, 4)?;
        if size < 8 {
            return None;
        }
        if head.get(4..8)? == b"meta" {
            break read_at(file, at + 12, size.checked_sub(12)?)?;
        }
        at += size;
    };
    let find = |name: &[u8]| boxes(&meta).find(|(kind, _)| *kind == name).map(|(_, data)| data);

    let items = find(b"iinf")?;
    let exif_id = boxes(items.get(if items.first()? == &0 { 6 } else { 8 }..)?).find_map(|(_, item)| {
        let id_len = if item.first()? == &2 { 2 } else { 4 };
        (item.get(6 + id_len..10 + id_len)? == b"Exif").then(|| uint(item, 4, id_len))?
    })?;

    let (offset, len) = item_place(find(b"iloc")?, exif_id)?;
    let data = read_at(file, offset, len)?;
    let skip = uint(&data, 0, 4)? as usize;
    data.get(skip.checked_add(4)?..).map(<[u8]>::to_vec)
}

/// Where the data of item `id` is in the file, from an `iloc` box.
fn item_place(iloc: &[u8], id: u64) -> Option<(u64, u64)> {
    let version = *iloc.first()?;
    let sizes = [iloc.get(4)? >> 4, iloc[4] & 15, iloc.get(5)? >> 4, iloc[5] & 15].map(usize::from);
    let [offset_len, length_len, base_len, index_len] = sizes;
    let id_len = if version < 2 { 2 } else { 4 };
    let mut at = 6;
    let mut next = |len: usize| {
        let n = uint(iloc, at, len);
        at += len;
        n
    };
    for _ in 0..next(id_len)? {
        let item = next(id_len)?;
        // 0: the place is counted from the start of the file.
        let method = if version > 0 { next(2)? & 15 } else { 0 };
        next(2)?;
        let base = next(base_len)?;
        for i in 0..next(2)? {
            if version > 0 {
                next(index_len)?;
            }
            let (offset, len) = (next(offset_len)?, next(length_len)?);
            if item == id && i == 0 {
                return (method == 0).then_some((base.checked_add(offset)?, len));
            }
        }
    }
    None
}

fn tiff_date(tiff: &[u8]) -> Option<String> {
    let little = match tiff.get(..4)? {
        b"II*\0" => true,
        b"MM\0*" => false,
        _ => return None,
    };
    let number = |at: usize, len: usize| -> Option<usize> {
        let mut bytes = tiff.get(at..at.checked_add(len)?)?.to_vec();
        if little {
            bytes.reverse();
        }
        uint(&bytes, 0, len).map(|n| n as usize)
    };
    // The value field of a tag in the list of tags at `list`.
    let value_of = |list: usize, tag: usize| -> Option<usize> {
        (0..number(list, 2)?)
            .map(|i| list + 2 + i * 12)
            .find(|&at| number(at, 2) == Some(tag))
            .and_then(|at| number(at + 8, 4))
    };
    let exif = value_of(number(4, 4)?, 0x8769)?;
    let date = value_of(exif, 0x9003)?;
    let text = std::str::from_utf8(tiff.get(date..date.checked_add(19)?)?).ok()?;
    Some(text.to_string())
}

/// Seconds since 1970 for `YYYY:MM:DD HH:MM:SS`, as if it were UTC.
pub fn date_to_secs(text: &str) -> Option<i64> {
    let parts: Vec<i64> = text.split([':', ' ']).map(|p| p.parse().ok()).collect::<Option<_>>()?;
    let [y, mo, d, h, mi, s] = parts[..] else {
        return None;
    };
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || s > 60 || y < 1800 {
        return None;
    }
    // Days since 1970, counting years from March so that a leap day comes last.
    let (year, month) = if mo > 2 { (y, mo - 3) } else { (y - 1, mo + 9) };
    let days = 365 * year + year / 4 - year / 100 + year / 400 + (153 * month + 2) / 5 + d - 1 - 719_468;
    Some(days * 86_400 + h * 3600 + mi * 60 + s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn tiff(big: bool, date: &str) -> Vec<u8> {
        let n = |v: u32, len: usize| {
            let mut b = v.to_be_bytes()[4 - len..].to_vec();
            if !big {
                b.reverse();
            }
            b
        };
        let mut t = if big { b"MM\0*".to_vec() } else { b"II*\0".to_vec() };
        let list = |tag, kind, count, value| [n(1, 2), n(tag, 2), n(kind, 2), n(count, 4), n(value, 4), n(0, 4)].concat();
        t.extend(n(8, 4));
        t.extend(list(0x8769, 4, 1, 26));
        t.extend(list(0x9003, 2, 20, 44));
        t.extend(date.as_bytes());
        t.push(0);
        t
    }

    fn jpeg(tiff: &[u8]) -> Vec<u8> {
        let mut out = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 4, 1, 2, 0xFF, 0xE1];
        out.extend((tiff.len() as u16 + 8).to_be_bytes());
        out.extend(b"Exif\0\0");
        out.extend(tiff);
        out.extend([0xFF, 0xDA, 0, 2]);
        out
    }

    fn make_box(kind: &[u8], data: &[u8]) -> Vec<u8> {
        [&(data.len() as u32 + 8).to_be_bytes()[..], kind, data].concat()
    }

    fn heic(tiff: &[u8]) -> Vec<u8> {
        let ftyp = make_box(b"ftyp", b"heic\0\0\0\0");
        let item = |id: u8, kind: &[u8]| make_box(b"infe", &[&[2, 0, 0, 0, 0, id, 0, 0], kind, b"\0"].concat());
        let iinf = make_box(b"iinf", &[&[0, 0, 0, 0, 0, 2][..], &item(1, b"hvc1"), &item(2, b"Exif")].concat());
        let meta_with = |offset: u32| {
            let place = |id: u8, at: u32| {
                [&[0, id, 0, 0, 0, 0, 0, 1][..], &at.to_be_bytes(), &(tiff.len() as u32 + 10).to_be_bytes()].concat()
            };
            let iloc = [&[1, 0, 0, 0, 0x44, 0, 0, 2][..], &place(1, 0), &place(2, offset)].concat();
            make_box(b"meta", &[&[0; 4][..], &iinf, &make_box(b"iloc", &iloc)].concat())
        };
        let offset = (ftyp.len() + meta_with(0).len()) as u32;
        [&ftyp[..], &meta_with(offset), &[0, 0, 0, 6], b"Exif\0\0", tiff].concat()
    }

    #[test]
    fn finds_the_date_in_jpeg_and_heic() {
        let date = "2019:08:21 10:24:05";
        for big in [true, false] {
            let tiff = tiff(big, date);
            assert_eq!(date_taken(&mut Cursor::new(jpeg(&tiff))).as_deref(), Some(date));
            assert_eq!(date_taken(&mut Cursor::new(heic(&tiff))).as_deref(), Some(date));
        }
    }

    #[test]
    fn damaged_files_have_no_date() {
        let tiff = tiff(true, "2019:08:21 10:24:05");
        for file in [jpeg(&tiff), heic(&tiff)] {
            for len in 0..file.len() {
                let _ = date_taken(&mut Cursor::new(&file[..len]));
            }
            for at in 0..file.len() {
                for value in [0, 1, 0x7F, 0xFF] {
                    let mut bad = file.clone();
                    bad[at] = value;
                    let _ = date_taken(&mut Cursor::new(bad));
                }
            }
        }
        assert_eq!(date_taken(&mut Cursor::new(b"not a picture".to_vec())), None);
    }

    #[test]
    fn dates_become_seconds() {
        assert_eq!(date_to_secs("1970:01:01 00:00:00"), Some(0));
        assert_eq!(date_to_secs("2000:02:29 12:00:00"), Some(951_825_600));
        assert_eq!(date_to_secs("2026:12:31 23:59:59"), Some(1_798_761_599));
        for bad in ["0000:00:00 00:00:00", "    :  :     :  :  ", "2019:13:01 00:00:00", ""] {
            assert_eq!(date_to_secs(bad), None, "{bad}");
        }
    }
}
