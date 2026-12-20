use std::mem;
use std::path::{Path, PathBuf};
use std::ptr;

use native_windows_gui as nwg;

use crate::album_designs;
use crate::album_export;
use crate::color_correction::ColorCorrectionParams;
use crate::db::models::ImageRecord;
use crate::image_viewer;
use crate::pdf;

/// The options collected by the Export dialog (`export_modal.rs`) and handed to the Exporting
/// dialog's worker thread (`export_progress_modal.rs`) to act on.
#[derive(Debug, Clone)]
pub struct ExportOptions {
    pub recompression: Recompression,
    /// The requested resize target, or `None` for no resizing. Always `None` when
    /// `recompression` is `Recompression::None` — resizing implies re-encoding.
    pub rescale: Option<RescaleTarget>,
    pub output_dir: PathBuf,
}

/// A rescale request: at least one of `width`/`height` must be set (enforced by
/// `export_modal::validate`) — the image is always scaled to preserve its original aspect ratio,
/// so the other dimension, if omitted, is derived rather than requested directly. See
/// [`scaled_output_size`] for how a request with both set is resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RescaleTarget {
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// What happened over the course of one export run, reported by the Exporting dialog's worker
/// thread once it stops (whether by finishing or by Abort).
#[derive(Debug, Default)]
pub struct ExportOutcome {
    pub copied: usize,
    pub total: usize,
    pub aborted: bool,
    /// One message per picture that failed to copy/encode — collected rather than treated as
    /// fatal, so one bad file doesn't stop the rest of the collection from exporting.
    pub errors: Vec<String>,
}

/// A human-readable summary of `outcome`, shown after an export that was aborted or hit errors
/// (a fully clean, non-aborted export stays silent, matching `App::scan_finished`'s lack of a
/// success popup).
pub fn summary_message(outcome: &ExportOutcome) -> String {
    let mut message = if outcome.aborted {
        format!("Export aborted after {} of {} pictures.", outcome.copied, outcome.total)
    } else {
        format!("Exported {} of {} pictures.", outcome.copied, outcome.total)
    };
    if !outcome.errors.is_empty() {
        message.push_str("\n\nThe following pictures failed:\n");
        message.push_str(&outcome.errors.join("\n"));
    }
    message
}

/// The three export recompression choices: a byte-identical copy, or a JPEG re-encode at one of
/// two fixed quality levels. `Large`/`Small` are the only variants that trigger the WIC encode
/// pipeline in [`export_one`] — `None` is always a plain `std::fs::copy`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Recompression {
    #[default]
    None,
    Large,
    Small,
}

impl Recompression {
    /// The JPEG quality (0.0-1.0) to encode at, or `None` for `Recompression::None` (no
    /// re-encoding happens at all in that case).
    pub fn jpeg_quality(self) -> Option<f32> {
        match self {
            Recompression::None => None,
            Recompression::Large => Some(0.8),
            Recompression::Small => Some(0.5),
        }
    }
}

/// How many digits are needed to print `picture_count` itself — the width every exported
/// filename's index prefix is zero-padded to, so e.g. a 125-picture collection numbers files
/// `001_`..`125_`.
pub fn digit_count(picture_count: usize) -> usize {
    picture_count.to_string().len()
}

/// The destination filename for the `index_1_based`-th picture (1-based) in a collection:
/// `original_file_name` prefixed with its zero-padded index. Recompressing (`Large`/`Small`)
/// swaps the extension to `jpg` (the file is being re-encoded as JPEG regardless of its source
/// format); `Recompression::None` keeps the original extension, since the file is copied as-is.
pub fn indexed_file_name(
    index_1_based: usize,
    digit_count: usize,
    original_file_name: &str,
    recompression: Recompression,
) -> String {
    let stem = Path::new(original_file_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(original_file_name);
    let extension = match recompression {
        Recompression::None => Path::new(original_file_name).extension().and_then(|s| s.to_str()),
        Recompression::Large | Recompression::Small => Some("jpg"),
    };
    let prefix = format!("{index_1_based:0digit_count$}");
    match extension {
        Some(extension) if !extension.is_empty() => format!("{prefix}_{stem}.{extension}"),
        _ => format!("{prefix}_{stem}"),
    }
}

/// The aspect-ratio-preserving output size for `target` against `source_size` (the image's
/// actual size in its final, post-rotation orientation — i.e. what the user perceives as "the
/// photo"'s width/height). Exactly one of `target.width`/`target.height` drives the scale
/// directly; the other dimension is derived to keep `source_size`'s aspect ratio. When both are
/// given, whichever one is numerically *closer* to `source_size`'s matching dimension drives the
/// scale — measured as plain pixel distance, not a ratio — so the image is resized as little as
/// possible to satisfy the request.
pub fn scaled_output_size(source_size: (u32, u32), target: RescaleTarget) -> (u32, u32) {
    let (source_width, source_height) = source_size;

    let from_width = |width: u32| -> (u32, u32) {
        let height = ((source_height as f64) * (width as f64) / (source_width as f64)).round().max(1.0);
        (width, height as u32)
    };
    let from_height = |height: u32| -> (u32, u32) {
        let width = ((source_width as f64) * (height as f64) / (source_height as f64)).round().max(1.0);
        (width as u32, height)
    };

    match (target.width, target.height) {
        (Some(width), None) => from_width(width),
        (None, Some(height)) => from_height(height),
        (None, None) => source_size,
        (Some(width), Some(height)) => {
            let width_distance = (source_width as i64 - width as i64).abs();
            let height_distance = (source_height as i64 - height as i64).abs();
            if width_distance <= height_distance {
                from_width(width)
            } else {
                from_height(height)
            }
        }
    }
}

/// Whether `path` exists and already contains at least one entry — used to warn before exporting
/// into a directory that isn't empty. A path that doesn't exist (or can't be read) is treated as
/// "not non-empty": `export_progress_modal`'s worker thread creates it via `create_dir_all`
/// before writing anything.
pub fn directory_is_non_empty(path: &Path) -> bool {
    std::fs::read_dir(path).map(|mut entries| entries.next().is_some()).unwrap_or(false)
}

/// Exports a single picture from `src` to `dest`.
///
/// `Recompression::None` is a plain, byte-identical `std::fs::copy` — no WIC/COM involved, no
/// rotation or color correction applied. `Large`/`Small` decode the full-resolution source,
/// optionally resize it to `rescale` (aspect-ratio-preserving — see `scaled_output_size` —
/// computed against the image's *final*, post-rotation orientation, then converted back to a
/// pre-rotation resize target via a width/height swap when `rotation_degrees` is 90/270, exactly
/// as `image_viewer::decode_and_fit` already does for on-screen display, since resizing happens
/// before rotating), bake in `color_params` (if the photo has ever had Auto Correct run on it)
/// and `rotation_degrees` via the same WIC helpers `image_viewer` uses for display — in that
/// order, mirroring `decode_and_fit`'s own "materialize -> correct -> rotate" sequence — and
/// re-encode as JPEG at the chosen quality. This is the one part of the export feature with no
/// prior WIC-encoder precedent in this codebase (decode/scale/correct/rotate all reuse
/// `image_viewer`'s helpers; encoding is new) — it has no unit tests, matching this codebase's
/// existing practice of leaving WIC COM calls (`image_viewer::rotate_frame`/`materialize_bitmap`/
/// `apply_color_correction`) untested and verified manually instead.
pub fn export_one(
    src: &Path,
    dest: &Path,
    rotation_degrees: i32,
    color_params: Option<ColorCorrectionParams>,
    recompression: Recompression,
    rescale: Option<RescaleTarget>,
) -> Result<(), String> {
    let Some(quality) = recompression.jpeg_quality() else {
        return std::fs::copy(src, dest).map(|_| ()).map_err(|e| e.to_string());
    };

    let decoder = nwg::ImageDecoder::new().map_err(|e| e.to_string())?;
    let source = decoder.from_filename(&src.to_string_lossy()).map_err(|e| e.to_string())?;
    let frame = source.frame(0).map_err(|e| e.to_string())?;

    let scaled = match rescale {
        Some(target) => {
            let post_rotation_size = image_viewer::swapped_for_rotation(frame.size(), rotation_degrees);
            let output_size = scaled_output_size(post_rotation_size, target);
            // Resizing happens before rotating, so the target passed to `resize_image` is the
            // pre-rotation size that will *become* `output_size` once rotated — the same swap
            // used to get from `frame.size()` to `post_rotation_size` above, applied in reverse
            // (`swapped_for_rotation` is its own inverse).
            let pre_rotation_target = image_viewer::swapped_for_rotation(output_size, rotation_degrees);
            decoder
                .resize_image(&frame, [pre_rotation_target.0, pre_rotation_target.1])
                .map_err(|e| e.to_string())?
        }
        None => frame,
    };

    let materialized = image_viewer::materialize_bitmap(&decoder, &scaled)
        .ok_or_else(|| "Failed to prepare the image for rotation".to_string())?;
    let corrected = match color_params {
        Some(params) => image_viewer::apply_color_correction(&decoder, &materialized, &params)
            .ok_or_else(|| "Failed to apply color correction".to_string())?,
        None => materialized,
    };
    let rotated = image_viewer::rotate_frame(&decoder, &corrected, rotation_degrees)
        .ok_or_else(|| "Failed to apply rotation".to_string())?;

    write_jpeg(&decoder, &rotated, dest, quality)
}

/// Encodes `image` as a JPEG file at `dest` via WIC's `IWICBitmapEncoder`, at `quality` (0.0-1.0).
fn write_jpeg(decoder: &nwg::ImageDecoder, image: &nwg::ImageData, dest: &Path, quality: f32) -> Result<(), String> {
    encode(decoder, image, Encoding::Jpeg(quality), Sink::File(dest)).map(|_| ())
}

/// `image` as JPEG bytes at `quality` (0.0-1.0) — the stored thumbnails (`thumbnails`).
pub(crate) fn encode_jpeg_bytes(decoder: &nwg::ImageDecoder, image: &nwg::ImageData, quality: f32) -> Result<Vec<u8>, String> {
    encode(decoder, image, Encoding::Jpeg(quality), Sink::Memory)
}

/// The file format `encode` writes.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Encoding {
    /// JPEG at a quality of 0.0-1.0.
    Jpeg(f32),
    /// Lossless PNG, 8-bit RGB.
    Png,
}

/// Where `encode` writes: a file, or memory (the bytes are returned).
enum Sink<'a> {
    File(&'a Path),
    Memory,
}

/// Encodes `image` via WIC's `IWICBitmapEncoder`, converted to 24bpp BGR first (so a PNG always
/// comes out as 8-bit RGB without alpha, and a JPEG's encoder never has to guess). Returns the
/// encoded bytes for `Sink::Memory` (an `IStream` on an `HGLOBAL`, read back after commit), and
/// an empty `Vec` for `Sink::File`. The COM interop has no unit tests, as with the rest of this
/// codebase's WIC calls; it's verified by exporting.
fn encode(decoder: &nwg::ImageDecoder, image: &nwg::ImageData, encoding: Encoding, sink: Sink) -> Result<Vec<u8>, String> {
    use winapi::shared::winerror::S_OK;
    use winapi::shared::wtypes::VT_R4;
    use winapi::um::oaidl::VARIANT;
    use winapi::um::objidlbase::{IStream, STREAM_SEEK_SET};
    use winapi::um::ocidl::{IPropertyBag2, PROPBAG2};
    use winapi::um::wincodec::{
        GUID_ContainerFormatJpeg, GUID_ContainerFormatPng, GUID_WICPixelFormat24bppBGR, IWICBitmapEncoder, IWICBitmapFrameEncode,
        IWICBitmapSource, IWICImagingFactory, IWICStream, WICBitmapEncoderNoCache, WICConvertBitmapSource,
    };
    use winapi::um::winnt::GENERIC_WRITE;

    let (width, height) = image.size();
    let mut quality_property_name = to_wide_null("ImageQuality");

    /// Releases a COM pointer when it goes out of scope (null is skipped).
    struct Release<T>(*mut T);
    impl<T> Drop for Release<T> {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { (&*(self.0 as *mut winapi::um::unknwnbase::IUnknown)).Release() };
            }
        }
    }

    unsafe {
        let factory = &*(decoder.factory as *const IWICImagingFactory);

        let mut converted: *mut IWICBitmapSource = ptr::null_mut();
        if WICConvertBitmapSource(&GUID_WICPixelFormat24bppBGR, image.frame as *const IWICBitmapSource, &mut converted) != S_OK {
            return Err("Failed to convert the image's pixel format".to_string());
        }
        let converted = Release(converted);

        // The stream the encoder writes to.
        let stream: Release<IStream> = match sink {
            Sink::File(dest) => {
                let wide_dest = to_wide_null(&dest.to_string_lossy());
                let mut stream: *mut IWICStream = ptr::null_mut();
                if factory.CreateStream(&mut stream) != S_OK {
                    return Err("Failed to create an output stream".to_string());
                }
                let stream = Release(stream as *mut IStream);
                if (&*(stream.0 as *mut IWICStream)).InitializeFromFilename(wide_dest.as_ptr(), GENERIC_WRITE) != S_OK {
                    return Err(format!("Failed to open {} for writing", dest.display()));
                }
                stream
            }
            Sink::Memory => {
                let mut stream: *mut IStream = ptr::null_mut();
                if winapi::um::combaseapi::CreateStreamOnHGlobal(ptr::null_mut(), 1, &mut stream) != S_OK {
                    return Err("Failed to create a memory stream".to_string());
                }
                Release(stream)
            }
        };

        let container = match encoding {
            Encoding::Jpeg(_) => &GUID_ContainerFormatJpeg,
            Encoding::Png => &GUID_ContainerFormatPng,
        };
        let mut encoder: *mut IWICBitmapEncoder = ptr::null_mut();
        if factory.CreateEncoder(container, ptr::null(), &mut encoder) != S_OK {
            return Err("Failed to create an image encoder".to_string());
        }
        let encoder = Release(encoder);
        if (&*encoder.0).Initialize(stream.0, WICBitmapEncoderNoCache) != S_OK {
            return Err("Failed to initialize the image encoder".to_string());
        }

        let mut frame_encode: *mut IWICBitmapFrameEncode = ptr::null_mut();
        let mut property_bag: *mut IPropertyBag2 = ptr::null_mut();
        if (&*encoder.0).CreateNewFrame(&mut frame_encode, &mut property_bag) != S_OK {
            return Err("Failed to create an image frame".to_string());
        }
        let frame_encode = Release(frame_encode);
        let property_bag = Release(property_bag);

        if let Encoding::Jpeg(quality) = encoding {
            let mut option: PROPBAG2 = mem::zeroed();
            option.pstrName = quality_property_name.as_mut_ptr();
            let mut variant: VARIANT = mem::zeroed();
            let tag = variant.n1.n2_mut();
            tag.vt = VT_R4 as _;
            *tag.n3.fltVal_mut() = quality;
            if (&*property_bag.0).Write(1, &option, &variant) != S_OK {
                return Err("Failed to set the JPEG quality".to_string());
            }
        }

        if (&*frame_encode.0).Initialize(property_bag.0) != S_OK {
            return Err("Failed to initialize the image frame".to_string());
        }
        if (&*frame_encode.0).SetSize(width, height) != S_OK {
            return Err("Failed to set the image size".to_string());
        }
        let mut format = GUID_WICPixelFormat24bppBGR;
        if (&*frame_encode.0).SetPixelFormat(&mut format) != S_OK {
            return Err("Failed to set the image's pixel format".to_string());
        }
        if (&*frame_encode.0).WriteSource(converted.0, ptr::null()) != S_OK {
            return Err("Failed to write the image data".to_string());
        }
        if (&*frame_encode.0).Commit() != S_OK {
            return Err("Failed to finish the image frame".to_string());
        }
        if (&*encoder.0).Commit() != S_OK {
            return Err("Failed to finish writing the image".to_string());
        }

        let Sink::Memory = sink else { return Ok(Vec::new()) };
        let stream = &*stream.0;
        let mut end: winapi::shared::ntdef::ULARGE_INTEGER = mem::zeroed();
        let zero: winapi::shared::ntdef::LARGE_INTEGER = mem::zeroed();
        // Seeking to the end from the start reports the length.
        if stream.Seek(zero, winapi::um::objidlbase::STREAM_SEEK_END, &mut end) != S_OK {
            return Err("Failed to read the encoded image".to_string());
        }
        let length = *end.QuadPart() as usize;
        if stream.Seek(zero, STREAM_SEEK_SET, ptr::null_mut()) != S_OK {
            return Err("Failed to read the encoded image".to_string());
        }
        let mut bytes = vec![0u8; length];
        let mut filled = 0usize;
        while filled < length {
            let mut read = 0u32;
            let chunk = (length - filled).min(u32::MAX as usize) as u32;
            let hr = stream.Read(bytes[filled..].as_mut_ptr() as *mut _, chunk, &mut read);
            if hr < 0 || read == 0 {
                return Err("Failed to read the encoded image".to_string());
            }
            filled += read as usize;
        }
        Ok(bytes)
    }
}

// ---- Album export: one photo, ready for the PDF ----

/// A photo made ready for the album PDF (`album_export`).
pub enum PreparedPhoto {
    /// A JPEG — the original file, untouched (High), or a re-encoded crop (Low/Medium) — and the
    /// part of it (x, y, width, height in its pixels) that fills the area.
    Jpeg { bytes: Vec<u8>, info: pdf::JpegInfo, crop: (f64, f64, f64, f64) },
    /// A lossless PNG of exactly the part that fills the area (High, when the photo is edited
    /// or not a JPEG).
    Png { bytes: Vec<u8> },
}

/// Makes the photo at `src` ready for a photo area `area_mm` big showing `crop` of it, with all
/// of `record`'s image settings — its rotation and its Auto Correct (with its blend) — baked
/// in, at `quality`:
///
/// - **High**, for an unedited (no rotation, no Auto Correct) grey or RGB JPEG: the file's own
///   bytes, so the picture is exactly as taken; the PDF crops it.
/// - **High** otherwise: the visible part, full resolution, as lossless PNG.
/// - **Medium/Low**: the visible part, scaled down to at most 300/150 DPI at its printed size
///   (`album_export::target_pixels`), as JPEG at 90 %/75 %.
///
/// Rotation, correction and cropping follow the canvas (`image_viewer::decode_and_fit`): the
/// crop is taken from the rotated photo. The WIC pipeline mirrors `export_one`'s "materialize ->
/// correct -> rotate" before clipping and scaling. A photo WIC can't decode (e.g. RAW) is an
/// `Err`, which the export reports and skips.
pub fn prepare_album_photo(
    decoder: &nwg::ImageDecoder,
    src: &Path,
    record: &ImageRecord,
    area_mm: (f64, f64),
    crop: album_designs::Crop,
    quality: album_export::Quality,
) -> Result<PreparedPhoto, String> {
    let (rotation, color_params) = image_viewer::render_corrections(record);

    if quality.jpeg_quality().is_none() && rotation == 0 && color_params.is_none() {
        let bytes = std::fs::read(src).map_err(|e| e.to_string())?;
        if let Some(info) = pdf::jpeg_info(&bytes).filter(|i| matches!(i.components, 1 | 3)) {
            let (x, y, w, h) = album_designs::crop_rect(info.size, area_mm, crop);
            return Ok(PreparedPhoto::Jpeg { bytes, info, crop: (x as f64, y as f64, w as f64, h as f64) });
        }
    }

    let source = decoder.from_filename(&src.to_string_lossy()).map_err(|_| "This picture's file type can't be exported".to_string())?;
    let frame = source.frame(0).map_err(|e| e.to_string())?;
    let materialized = image_viewer::materialize_bitmap(decoder, &frame).ok_or_else(|| "Failed to read the picture".to_string())?;
    let corrected = match color_params {
        Some(params) => image_viewer::apply_color_correction(decoder, &materialized, &params)
            .ok_or_else(|| "Failed to apply color correction".to_string())?,
        None => materialized,
    };
    let rotated = image_viewer::rotate_frame(decoder, &corrected, rotation).ok_or_else(|| "Failed to apply rotation".to_string())?;

    let (x, y, w, h) = album_designs::crop_rect(rotated.size(), area_mm, crop);
    let clipped = clip_image(decoder, &rotated, (x, y, w, h))?;
    let target = album_export::target_pixels((w as u32, h as u32), area_mm, quality.max_dpi());
    let scaled = if target == (w as u32, h as u32) { clipped } else { scale_image(decoder, &clipped, target)? };

    match quality.jpeg_quality() {
        Some(q) => {
            let bytes = encode(decoder, &scaled, Encoding::Jpeg(q), Sink::Memory)?;
            let info = pdf::jpeg_info(&bytes).ok_or_else(|| "The encoded picture is not a valid JPEG".to_string())?;
            Ok(PreparedPhoto::Jpeg { bytes, info, crop: (0.0, 0.0, info.size.0 as f64, info.size.1 as f64) })
        }
        None => Ok(PreparedPhoto::Png { bytes: encode(decoder, &scaled, Encoding::Png, Sink::Memory)? }),
    }
}

/// The `(x, y, width, height)` pixel rectangle of `image` (`IWICBitmapClipper`).
fn clip_image(decoder: &nwg::ImageDecoder, image: &nwg::ImageData, rect: (i32, i32, i32, i32)) -> Result<nwg::ImageData, String> {
    use winapi::shared::winerror::S_OK;
    use winapi::um::wincodec::{IWICBitmapClipper, IWICBitmapSource, IWICImagingFactory, WICRect};
    unsafe {
        let factory = &*(decoder.factory as *const IWICImagingFactory);
        let mut clipper: *mut IWICBitmapClipper = ptr::null_mut();
        if factory.CreateBitmapClipper(&mut clipper) != S_OK {
            return Err("Failed to crop the picture".to_string());
        }
        // Owned from here on, so it is released on every path.
        let clipped = nwg::ImageData { frame: clipper as *mut IWICBitmapSource };
        let wic_rect = WICRect { X: rect.0, Y: rect.1, Width: rect.2, Height: rect.3 };
        if (&*clipper).Initialize(image.frame as *const IWICBitmapSource, &wic_rect) != S_OK {
            return Err("Failed to crop the picture".to_string());
        }
        Ok(clipped)
    }
}

/// `image` scaled to `size` with WIC's Fant interpolation (the high-quality choice for
/// shrinking — `nwg::ImageDecoder::resize_image` doesn't let the mode be chosen).
fn scale_image(decoder: &nwg::ImageDecoder, image: &nwg::ImageData, size: (u32, u32)) -> Result<nwg::ImageData, String> {
    use winapi::shared::winerror::S_OK;
    use winapi::um::wincodec::{IWICBitmapScaler, IWICBitmapSource, IWICImagingFactory, WICBitmapInterpolationModeFant};
    unsafe {
        let factory = &*(decoder.factory as *const IWICImagingFactory);
        let mut scaler: *mut IWICBitmapScaler = ptr::null_mut();
        if factory.CreateBitmapScaler(&mut scaler) != S_OK {
            return Err("Failed to scale the picture".to_string());
        }
        let scaled = nwg::ImageData { frame: scaler as *mut IWICBitmapSource };
        if (&*scaler).Initialize(image.frame as *const IWICBitmapSource, size.0, size.1, WICBitmapInterpolationModeFant) != S_OK {
            return Err("Failed to scale the picture".to_string());
        }
        Ok(scaled)
    }
}

fn to_wide_null(s: &str) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    std::ffi::OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_message_reports_a_clean_completion() {
        let outcome = ExportOutcome { copied: 5, total: 5, aborted: false, errors: vec![] };
        assert_eq!(summary_message(&outcome), "Exported 5 of 5 pictures.");
    }

    #[test]
    fn summary_message_reports_an_abort() {
        let outcome = ExportOutcome { copied: 2, total: 5, aborted: true, errors: vec![] };
        assert_eq!(summary_message(&outcome), "Export aborted after 2 of 5 pictures.");
    }

    #[test]
    fn summary_message_lists_errors() {
        let outcome = ExportOutcome {
            copied: 4,
            total: 5,
            aborted: false,
            errors: vec!["beach.jpg: disk full".to_string()],
        };
        let message = summary_message(&outcome);
        assert!(message.contains("Exported 4 of 5 pictures."));
        assert!(message.contains("beach.jpg: disk full"));
    }

    #[test]
    fn digit_count_matches_the_digits_needed_to_print_the_count_itself() {
        assert_eq!(digit_count(0), 1);
        assert_eq!(digit_count(1), 1);
        assert_eq!(digit_count(9), 1);
        assert_eq!(digit_count(10), 2);
        assert_eq!(digit_count(99), 2);
        assert_eq!(digit_count(100), 3);
        assert_eq!(digit_count(125), 3);
        assert_eq!(digit_count(999), 3);
        assert_eq!(digit_count(1000), 4);
    }

    #[test]
    fn indexed_file_name_zero_pads_the_index_to_the_requested_width() {
        assert_eq!(indexed_file_name(1, 3, "beach.jpg", Recompression::None), "001_beach.jpg");
        assert_eq!(indexed_file_name(42, 3, "beach.jpg", Recompression::None), "042_beach.jpg");
        assert_eq!(indexed_file_name(125, 3, "beach.jpg", Recompression::None), "125_beach.jpg");
    }

    #[test]
    fn indexed_file_name_keeps_the_original_extension_when_not_recompressing() {
        assert_eq!(indexed_file_name(1, 2, "photo.CR2", Recompression::None), "01_photo.CR2");
        assert_eq!(indexed_file_name(1, 2, "photo.png", Recompression::None), "01_photo.png");
    }

    #[test]
    fn indexed_file_name_swaps_the_extension_to_jpg_when_recompressing() {
        assert_eq!(indexed_file_name(1, 2, "photo.CR2", Recompression::Large), "01_photo.jpg");
        assert_eq!(indexed_file_name(1, 2, "photo.png", Recompression::Small), "01_photo.jpg");
    }

    #[test]
    fn indexed_file_name_preserves_the_original_stem_unchanged() {
        assert_eq!(indexed_file_name(1, 1, "my.trip.photo.jpg", Recompression::None), "1_my.trip.photo.jpg");
    }

    #[test]
    fn jpeg_quality_maps_each_recompression_choice() {
        assert_eq!(Recompression::None.jpeg_quality(), None);
        assert_eq!(Recompression::Large.jpeg_quality(), Some(0.8));
        assert_eq!(Recompression::Small.jpeg_quality(), Some(0.5));
    }

    #[test]
    fn scaled_output_size_scales_from_width_alone() {
        let target = RescaleTarget { width: Some(400), height: None };
        assert_eq!(scaled_output_size((1000, 500), target), (400, 200));
    }

    #[test]
    fn scaled_output_size_scales_from_height_alone() {
        let target = RescaleTarget { width: None, height: Some(100) };
        assert_eq!(scaled_output_size((1000, 500), target), (200, 100));
    }

    #[test]
    fn scaled_output_size_with_both_uses_whichever_dimension_is_closer_to_the_source() {
        // Source is 1000x500. Width 900 is 100px away; height 100 is 400px away — width wins.
        let target = RescaleTarget { width: Some(900), height: Some(100) };
        assert_eq!(scaled_output_size((1000, 500), target), (900, 450));

        // Now height 450 (50px away) is closer than width 100 (900px away) — height wins.
        let target = RescaleTarget { width: Some(100), height: Some(450) };
        assert_eq!(scaled_output_size((1000, 500), target), (900, 450));
    }

    #[test]
    fn scaled_output_size_ties_break_toward_width() {
        // Both 100px away from the 1000x500 source.
        let target = RescaleTarget { width: Some(1100), height: Some(400) };
        assert_eq!(scaled_output_size((1000, 500), target), (1100, 550));
    }

    #[test]
    fn scaled_output_size_returns_the_source_unchanged_when_neither_dimension_is_given() {
        let target = RescaleTarget { width: None, height: None };
        assert_eq!(scaled_output_size((1000, 500), target), (1000, 500));
    }

    #[test]
    fn directory_is_non_empty_is_false_for_a_missing_path() {
        assert!(!directory_is_non_empty(Path::new("Z:\\this\\path\\does\\not\\exist\\at\\all")));
    }

    #[test]
    fn directory_is_non_empty_reflects_directory_contents() {
        let dir = std::env::temp_dir().join(format!("photomatic_export_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!directory_is_non_empty(&dir));

        std::fs::write(dir.join("file.txt"), b"x").unwrap();
        assert!(directory_is_non_empty(&dir));

        std::fs::remove_dir_all(&dir).unwrap();
    }

    // ---- Album export: the WIC pipeline and the whole PDF, end to end ----

    use crate::album_designs::Crop;
    use crate::album_export::{self, AlbumExportOptions, AlbumSnapshot, Quality};
    use crate::db::models::{AlbumRecord, AreaPhotoRecord, DesignAreaRecord, DesignRecord, TextAreaRecord};
    use std::sync::atomic::AtomicBool;

    fn init_com() {
        unsafe {
            winapi::um::combaseapi::CoInitializeEx(ptr::null_mut(), winapi::um::objbase::COINIT_APARTMENTTHREADED);
        }
    }

    /// A fresh, empty temporary directory for one test.
    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("photomatic_album_export_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Writes a `size`-pixel gradient JPEG to `path` through the same WIC encoder the export uses.
    fn write_test_jpeg(path: &Path, size: (u32, u32)) {
        use winapi::um::wincodec::{GUID_WICPixelFormat24bppBGR, IWICBitmap, IWICBitmapSource, IWICImagingFactory};
        let decoder = nwg::ImageDecoder::new().unwrap();
        let (w, h) = size;
        let stride = w * 3;
        let mut pixels = vec![0u8; (stride * h) as usize];
        for y in 0..h {
            for x in 0..w {
                let i = (y * stride + x * 3) as usize;
                pixels[i] = (x * 255 / w) as u8;
                pixels[i + 1] = (y * 255 / h) as u8;
                pixels[i + 2] = 128;
            }
        }
        unsafe {
            let factory = &*(decoder.factory as *const IWICImagingFactory);
            let mut bitmap: *mut IWICBitmap = ptr::null_mut();
            let hr = factory.CreateBitmapFromMemory(w, h, &GUID_WICPixelFormat24bppBGR, stride, pixels.len() as u32, pixels.as_ptr() as _, &mut bitmap);
            assert_eq!(hr, 0);
            let image = nwg::ImageData { frame: bitmap as *mut IWICBitmapSource };
            write_jpeg(&decoder, &image, path, 0.9).unwrap();
        }
    }

    fn photo_record(path: &str) -> ImageRecord {
        ImageRecord { key: "k1".to_string(), path: path.to_string(), image_type: "jpg".to_string(), ..ImageRecord::default() }
    }

    #[test]
    fn high_quality_embeds_an_unedited_jpeg_untouched() {
        init_com();
        let dir = temp_dir("high_original");
        let src = dir.join("a.jpg");
        write_test_jpeg(&src, (64, 48));
        let decoder = nwg::ImageDecoder::new().unwrap();
        let prepared = prepare_album_photo(&decoder, &src, &photo_record("a.jpg"), (20.0, 20.0), Crop::default(), Quality::High).unwrap();
        match prepared {
            PreparedPhoto::Jpeg { bytes, info, crop } => {
                assert_eq!(bytes, std::fs::read(&src).unwrap());
                assert_eq!(info.size, (64, 48));
                // A square area shows the photo's centre square.
                assert_eq!(crop, (8.0, 0.0, 48.0, 48.0));
            }
            PreparedPhoto::Png { .. } => panic!("an unedited JPEG must be embedded as it is"),
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn high_quality_bakes_a_rotation_into_a_lossless_png_of_the_visible_part() {
        init_com();
        let dir = temp_dir("high_rotated");
        let src = dir.join("a.jpg");
        write_test_jpeg(&src, (64, 48));
        let decoder = nwg::ImageDecoder::new().unwrap();
        let record = ImageRecord { rotation: Some(90), ..photo_record("a.jpg") };
        // Turned, the photo is 48 × 64; a square area shows its centre 48 × 48.
        let prepared = prepare_album_photo(&decoder, &src, &record, (20.0, 20.0), Crop::default(), Quality::High).unwrap();
        let PreparedPhoto::Png { bytes } = prepared else { panic!("an edited photo must become a PNG") };
        assert_eq!(pdf::parse_png(&bytes).unwrap().size, (48, 48));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn low_and_medium_quality_scale_to_their_dpi_and_reencode_as_jpeg() {
        init_com();
        let dir = temp_dir("low_medium");
        let src = dir.join("a.jpg");
        write_test_jpeg(&src, (640, 480));
        let decoder = nwg::ImageDecoder::new().unwrap();
        // A 40 × 30 mm area: 236 × 177 pixels at 150 DPI, 472 × 354 at 300 DPI.
        let record = ImageRecord {
            color_black_r: Some(10),
            color_black_g: Some(10),
            color_black_b: Some(10),
            color_white_r: Some(240),
            color_white_g: Some(240),
            color_white_b: Some(240),
            color_blend: Some(0.5),
            ..photo_record("a.jpg")
        };
        for (quality, expected) in [(Quality::Low, (236, 177)), (Quality::Medium, (472, 354))] {
            let prepared = prepare_album_photo(&decoder, &src, &record, (40.0, 30.0), Crop::default(), quality).unwrap();
            let PreparedPhoto::Jpeg { bytes, info, crop } = prepared else { panic!("{quality:?} must be a JPEG") };
            assert_eq!(info.size, expected, "{quality:?}");
            assert_eq!(pdf::jpeg_info(&bytes), Some(info));
            assert_eq!(crop, (0.0, 0.0, expected.0 as f64, expected.1 as f64));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_picture_that_cannot_be_decoded_is_an_error() {
        init_com();
        let dir = temp_dir("undecodable");
        let src = dir.join("a.cr2");
        std::fs::write(&src, b"not an image").unwrap();
        let decoder = nwg::ImageDecoder::new().unwrap();
        for quality in [Quality::High, Quality::Low] {
            assert!(prepare_album_photo(&decoder, &src, &photo_record("a.cr2"), (20.0, 20.0), Crop::default(), quality).is_err());
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A two-page, single-sided album: page 1 has a design with one bordered, rounded, turned
    /// photo area holding `a.jpg`; page 2 uses the same design with a missing photo, and has a
    /// text area.
    fn snapshot(dir: &Path) -> AlbumSnapshot {
        let album = AlbumRecord {
            id: 1,
            guid: String::new(),
            collection_id: 1,
            name: "Trip".to_string(),
            paper_size: "A5".to_string(),
            orientation: "portrait".to_string(),
            margin_mm: 10.0,
            page_count: 2,
            page_limit: None,
            double_sided: false,
            current_page: 1,
            settings_locked: false,
            default_border_width_mm: 0.0,
            default_corner_radius_mm: 0.0,
            paper: None,
        };
        let area = DesignAreaRecord {
            id: 10,
            guid: String::new(),
            design_id: 5,
            center_x_mm: 70.0,
            center_y_mm: 80.0,
            width_mm: 80.0,
            height_mm: 60.0,
            rotation_deg: 10.0,
            layer: 1,
            letter_order: 0,
            corner_radius_mm: 4.0,
            border_width_mm: 2.0,
            border_color: 0x336699,
        };
        let placement = |first_page: i64, key: &str| AreaPhotoRecord { first_page, area_id: 10, image_key: key.to_string(), crop_zoom: 1.0, crop_x: 0.5, crop_y: 0.5 };
        let text = TextAreaRecord {
            text: "Sommer \u{e6}\u{f8}\u{e5}".to_string(),
            ..crate::album_text::new_text_area(1, 2, crate::album_designs::Geom { center: (70.0, 150.0), size: (100.0, 20.0), rotation_deg: 0.0 }, &[])
        };
        AlbumSnapshot {
            album,
            designs: vec![DesignRecord { id: 5, album_id: 1, kind: "page".to_string(), ..Default::default() }],
            selections: vec![(1, 5), (2, 5)],
            areas: vec![area],
            photos: vec![placement(1, "k1"), placement(2, "k2")],
            images: [
                ("k1".to_string(), photo_record("a.jpg")),
                ("k2".to_string(), ImageRecord { key: "k2".to_string(), ..photo_record("missing.jpg") }),
            ]
            .into_iter()
            .collect(),
            text_areas: vec![text],
            source_dir: dir.to_path_buf(),
        }
    }

    #[test]
    fn an_album_exports_to_a_complete_pdf_at_every_quality() {
        init_com();
        let dir = temp_dir("whole_album");
        write_test_jpeg(&dir.join("a.jpg"), (320, 240));
        let snapshot = snapshot(&dir);
        for quality in [Quality::High, Quality::Medium, Quality::Low] {
            let output = dir.join(format!("{quality:?}.pdf"));
            let seen = std::cell::RefCell::new(Vec::new());
            let outcome = album_export::export_album(
                &snapshot,
                &AlbumExportOptions { output: output.clone(), quality, page_mm: (210.0, 297.0) },
                &|p| seen.borrow_mut().push(p),
                &AtomicBool::new(false),
            );
            assert_eq!((outcome.pages_written, outcome.total_pages, outcome.cancelled, outcome.failed), (2, 2, false, false), "{quality:?}");
            assert_eq!(outcome.errors.len(), 1, "the missing photo: {:?}", outcome.errors);
            assert!(outcome.errors[0].starts_with("Page 2: missing.jpg"));

            let bytes = std::fs::read(&output).unwrap();
            let text = String::from_utf8_lossy(&bytes);
            assert!(text.starts_with("%PDF-1.4"));
            assert!(text.trim_end().ends_with("%%EOF"));
            assert!(text.contains("/Count 2"));
            // The unedited JPEG goes in as-is at High, re-encoded at Medium/Low: JPEG either way.
            assert!(text.contains("/DCTDecode"));
            assert!(!album_export::partial_path(&output).exists());

            // Page 1: one picture; page 2: one (missing) picture, still counted.
            let last = *seen.borrow().last().unwrap();
            assert_eq!((last.page, last.pages, last.picture, last.pictures), (2, 2, 1, 1));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn each_border_is_drawn_at_its_areas_layer() {
        init_com();
        let dir = temp_dir("borders_layered");
        write_test_jpeg(&dir.join("a.jpg"), (64, 48));
        let mut snapshot = snapshot(&dir);
        // Two bordered areas side by side, each holding the photo, on a one-page album.
        snapshot.album.page_count = 1;
        let left = DesignAreaRecord { rotation_deg: 0.0, center_x_mm: 40.0, width_mm: 40.0, ..snapshot.areas[0].clone() };
        let right = DesignAreaRecord { id: 11, center_x_mm: 80.0, layer: 2, ..left.clone() };
        snapshot.areas = vec![left, right];
        snapshot.photos = vec![snapshot.photos[0].clone(), AreaPhotoRecord { area_id: 11, ..snapshot.photos[0].clone() }];
        snapshot.text_areas.clear();
        let output = dir.join("album.pdf");
        let outcome = album_export::export_album(&snapshot, &AlbumExportOptions { output: output.clone(), quality: Quality::Low, page_mm: (210.0, 297.0) }, &|_| {}, &AtomicBool::new(false));
        assert!(outcome.errors.is_empty(), "{:?}", outcome.errors);
        let bytes = std::fs::read(&output).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        // Photo, its border, then the higher layer's photo over it and that one's border.
        let (first_image, last_image) = (text.find(" Do").expect("the photos are drawn"), text.rfind(" Do").unwrap());
        let (first_border, last_border) = (text.find("f*").expect("the borders are drawn"), text.rfind("f*").unwrap());
        assert!(first_image < first_border, "the lower area's border comes after its photo");
        assert!(first_border < last_image, "the higher area's photo covers the lower area's border");
        assert!(last_image < last_border, "the higher area's border comes after its photo");
        assert_eq!(text.matches("f*").count(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_a5_album_exports_onto_a3_paper() {
        init_com();
        let dir = temp_dir("a3_paper");
        write_test_jpeg(&dir.join("a.jpg"), (64, 48));
        let mut snapshot = snapshot(&dir);
        snapshot.album.page_count = 1;
        let output = dir.join("album.pdf");
        let options = AlbumExportOptions { output: output.clone(), quality: Quality::Low, page_mm: (297.0, 420.0) };
        let outcome = album_export::export_album(&snapshot, &options, &|_| {}, &AtomicBool::new(false));
        assert!(!outcome.failed, "{:?}", outcome.errors);
        let text = String::from_utf8_lossy(&std::fs::read(&output).unwrap()).to_string();
        let pt = |mm: f64| crate::pdf::num(mm * album_export::PT_PER_MM);
        let a3 = format!("/MediaBox [0 0 {} {}]", pt(297.0), pt(420.0));
        assert!(text.contains(&a3), "expected {a3}");
        // Scaled up twice (420 / 210, the tighter side), not drawn at A5 size.
        let k = crate::pdf::num(album_export::PT_PER_MM * album_export::output_scale((148.0, 210.0), (297.0, 420.0)));
        assert_eq!(album_export::output_scale((148.0, 210.0), (297.0, 420.0)), 2.0);
        assert!(text.contains(&format!("{k} 0 0 -{k}")), "the page is scaled by {k}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_cancelled_export_leaves_no_file_behind() {
        init_com();
        let dir = temp_dir("cancelled");
        write_test_jpeg(&dir.join("a.jpg"), (64, 48));
        let output = dir.join("album.pdf");
        let outcome = album_export::export_album(
            &snapshot(&dir),
            &AlbumExportOptions { output: output.clone(), quality: Quality::Low, page_mm: (210.0, 297.0) },
            &|_| {},
            &AtomicBool::new(true),
        );
        assert!(outcome.cancelled);
        assert_eq!(outcome.pages_written, 0);
        assert!(!output.exists());
        assert!(!album_export::partial_path(&output).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
