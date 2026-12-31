//! Has a file of its own because it changes the time zone for the whole process.
#![cfg(windows)]

use rust_explorer::exif::date_to_secs;
use rust_explorer::nav::set_local_utc_offset_secs;
use rust_explorer::taken::win::date_taken;

/// A JPEG file with nothing but a date taken.
fn picture(date: &str) -> Vec<u8> {
    let tag = |tag: u16, kind: u16, count: u32, value: u32| {
        let mut list = vec![0, 1];
        list.extend(tag.to_be_bytes());
        list.extend(kind.to_be_bytes());
        list.extend(count.to_be_bytes());
        list.extend(value.to_be_bytes());
        list.extend([0; 4]);
        list
    };
    let tiff = [
        b"MM\0*\0\0\0\x08".to_vec(),
        tag(0x8769, 4, 1, 26),
        tag(0x9003, 2, 20, 44),
        date.as_bytes().to_vec(),
        vec![0],
    ]
    .concat();
    let len = (tiff.len() as u16 + 8).to_be_bytes();
    [&[0xFF, 0xD8, 0xFF, 0xE1][..], &len, b"Exif\0\0", &tiff, &[0xFF, 0xD9]].concat()
}

#[test]
fn the_date_is_the_one_on_the_camera_in_any_time_zone() {
    let date = "2019:08:21 10:24:05";
    let file = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("date taken.jpg");
    std::fs::write(&file, picture(date)).unwrap();
    for hours in [0, 7, -5] {
        set_local_utc_offset_secs(hours * 3600);
        assert_eq!(date_taken(&file.to_string_lossy()), date_to_secs(date), "{hours}");
    }
}
