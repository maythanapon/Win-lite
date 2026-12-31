//! Draws PDF pages for the preview with the reader that is built into Windows.

use crate::model::IconPixels;
use crate::nav::strip_extended_length_prefix;
use windows::core::HSTRING;
use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
use windows::Graphics::Imaging::BitmapEncoder;
use windows::Storage::Streams::{DataReader, IRandomAccessStream, InMemoryRandomAccessStream};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
use windows::Win32::System::WinRT::CreateRandomAccessStreamOnFile;

/// Wide enough to read when the page fills the preview.
const WIDTH: f32 = 1200.0;
const MOST_HEIGHT: f32 = 8000.0;
const READ_ONLY: u32 = 0;

/// One page as a picture, and how many pages the file has.
pub fn render_page(path: &str, page: usize) -> Option<(IconPixels, usize)> {
    let path = strip_extended_length_prefix(path);
    // Waiting for Windows' answer needs a thread that does not belong to a window.
    let worker = std::thread::spawn(move || {
        let entered = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
        let result = render(&path, page).ok();
        if entered {
            unsafe { CoUninitialize() };
        }
        result
    });
    let (bmp, pages) = worker.join().ok()??;
    Some((from_bmp(&bmp)?, pages))
}

fn render(path: &str, page: usize) -> windows::core::Result<(Vec<u8>, usize)> {
    let file: IRandomAccessStream =
        unsafe { CreateRandomAccessStreamOnFile(&HSTRING::from(path), READ_ONLY)? };
    let document = PdfDocument::LoadFromStreamAsync(&file)?.get()?;
    let page = document.GetPage(page as u32)?;
    let size = page.Size()?;
    let width = WIDTH.min(MOST_HEIGHT * size.Width / size.Height.max(1.0));

    let options = PdfPageRenderOptions::new()?;
    options.SetDestinationWidth(width.max(1.0) as u32)?;
    options.SetBitmapEncoderId(BitmapEncoder::BmpEncoderId()?)?;
    let picture = InMemoryRandomAccessStream::new()?;
    page.RenderWithOptionsToStreamAsync(&picture, &options)?.get()?;

    let mut bmp = vec![0; picture.Size()? as usize];
    let reader = DataReader::CreateDataReader(&picture.GetInputStreamAt(0)?)?;
    reader.LoadAsync(bmp.len() as u32)?.get()?;
    reader.ReadBytes(&mut bmp)?;
    Ok((bmp, document.PageCount()? as usize))
}

/// Reads the uncompressed BMP that Windows writes.
fn from_bmp(bmp: &[u8]) -> Option<IconPixels> {
    let number = |at: usize| Some(i32::from_le_bytes(bmp.get(at..at + 4)?.try_into().ok()?));
    let start = number(10)? as usize;
    let (width, rows) = (number(18)? as usize, number(22)?);
    let bytes = usize::from(*bmp.get(28)?) / 8;
    let height = rows.unsigned_abs() as usize;
    if width == 0 || height == 0 || !(3..=4).contains(&bytes) {
        return None;
    }
    let stride = (width * bytes).next_multiple_of(4);
    let mut bgra = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        // Rows go from the bottom up unless the height is negative.
        let row = if rows > 0 { height - 1 - y } else { y };
        let at = start + row * stride;
        for pixel in bmp.get(at..at + width * bytes)?.chunks_exact(bytes) {
            bgra.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
        }
    }
    Some(IconPixels { width: width as u32, height: height as u32, bgra })
}
