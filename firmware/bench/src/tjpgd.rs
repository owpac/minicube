//! JPEG decoder in the ROM of the ESP32: TJpgDec R0.01 of ChaN.
//!
//! The ROM decoder is in `esp_rom/esp32/include/esp32/rom/tjpgd.h` and
//! `esp32.rom.ld` of ESP-IDF (`jd_prepare`, `jd_decomp`). It decodes
//! baseline JPEG only (no progressive JPEG), and gives RGB888 pixels in
//! blocks of one MCU (8 x 8 or 16 x 16 pixels), in raster order.

use std::ffi::c_void;
use std::slice;

use anyhow::{Result, bail};

/// `JDEC` of `tjpgd.h`. The decoder writes this structure.
#[repr(C)]
struct Decoder {
    dctr: u32,
    dptr: *mut u8,
    inbuf: *mut u8,
    dmsk: u8,
    scale: u8,
    msx: u8,
    msy: u8,
    qtid: [u8; 3],
    dcv: [i16; 3],
    nrst: u16,
    width: u32,
    height: u32,
    huffbits: [[*mut u8; 2]; 2],
    huffcode: [[*mut u16; 2]; 2],
    huffdata: [[*mut u8; 2]; 2],
    qttbl: [*mut i32; 4],
    workbuf: *mut c_void,
    mcubuf: *mut u8,
    pool: *mut c_void,
    sz_pool: u32,
    infunc: Option<InputFunction>,
    device: *mut c_void,
}

/// `JRECT` of `tjpgd.h`: the limits are inclusive.
#[repr(C)]
struct Rectangle {
    left: u16,
    right: u16,
    top: u16,
    bottom: u16,
}

type InputFunction = unsafe extern "C" fn(*mut Decoder, *mut u8, u32) -> u32;
type OutputFunction = unsafe extern "C" fn(*mut Decoder, *mut c_void, *mut Rectangle) -> u32;

unsafe extern "C" {
    fn jd_prepare(
        decoder: *mut Decoder,
        input: InputFunction,
        pool: *mut c_void,
        pool_size: u32,
        device: *mut c_void,
    ) -> i32;
    fn jd_decomp(decoder: *mut Decoder, output: OutputFunction, scale: u8) -> i32;
}

/// Size of the work area. The example `lcd/tjpgd` of ESP-IDF uses 3100
/// bytes with the ROM decoder.
pub const POOL_WORDS: usize = 1024;

/// Pixels of one MCU block, in RGB888.
pub struct Block<'a> {
    pub left: u16,
    pub top: u16,
    pub width: u16,
    pub height: u16,
    pub rgb: &'a [u8],
}

/// Size of a JPEG image, and its MCU size in pixels.
#[derive(Clone, Copy, Default)]
pub struct ImageInfo {
    pub width: u16,
    pub height: u16,
    pub mcu_width: u16,
    pub mcu_height: u16,
}

struct Session<'a, F> {
    data: &'a [u8],
    position: usize,
    info: ImageInfo,
    output: F,
    error: Option<anyhow::Error>,
}

/// Decodes a JPEG image from RAM. `output` gets the size of the image
/// and each block of pixels.
///
/// `pool` is the work area of the decoder: `POOL_WORDS` words. A word
/// array keeps the 4-byte alignment that the decoder needs.
pub fn decode<F>(data: &[u8], pool: &mut [u32], output: F) -> Result<ImageInfo>
where
    F: FnMut(&ImageInfo, &Block) -> Result<()>,
{
    let mut session = Session {
        data,
        position: 0,
        info: ImageInfo::default(),
        output,
        error: None,
    };
    // The 2 callbacks get the session from `decoder.device`. Thus this
    // function also uses the session only through this pointer.
    let session_pointer = &raw mut session;
    // SAFETY: the decoder structure is plain data, and `jd_prepare`
    // writes all its fields before `jd_decomp` reads them.
    let mut decoder: Decoder = unsafe { std::mem::zeroed() };
    let pool_size = u32::try_from(std::mem::size_of_val(pool))?;
    // SAFETY: the session and the pool stay valid during the 2 calls.
    let result = unsafe {
        jd_prepare(
            &mut decoder,
            read_input::<F>,
            pool.as_mut_ptr().cast(),
            pool_size,
            session_pointer.cast(),
        )
    };
    if result != 0 {
        bail!("jd_prepare: {}", result_name(result));
    }
    let info = ImageInfo {
        width: u16::try_from(decoder.width)?,
        height: u16::try_from(decoder.height)?,
        mcu_width: u16::from(decoder.msx) * 8,
        mcu_height: u16::from(decoder.msy) * 8,
    };
    // SAFETY: see above. The scale 0 gives the full size.
    let result = unsafe {
        (*session_pointer).info = info;
        jd_decomp(&mut decoder, write_output::<F>, 0)
    };
    // SAFETY: the decoder does not use the session after `jd_decomp`.
    if let Some(error) = unsafe { (*session_pointer).error.take() } {
        return Err(error);
    }
    if result != 0 {
        bail!("jd_decomp: {}", result_name(result));
    }
    Ok(info)
}

/// Gives the next bytes of the JPEG data to the decoder. A null buffer
/// asks to skip the bytes.
unsafe extern "C" fn read_input<F>(decoder: *mut Decoder, buffer: *mut u8, count: u32) -> u32 {
    // SAFETY: `decode` puts a pointer to its session in `device`.
    let session = unsafe { &mut *(*decoder).device.cast::<Session<F>>() };
    let available = session.data.len() - session.position;
    let count = (count as usize).min(available);
    if !buffer.is_null() {
        let source = &session.data[session.position..session.position + count];
        // SAFETY: the decoder gives a buffer of `count` bytes or more.
        unsafe { buffer.copy_from_nonoverlapping(source.as_ptr(), count) };
    }
    session.position += count;
    count as u32
}

/// Gives one block of decoded pixels to the output function. Gives 0
/// to stop the decoder after an error.
unsafe extern "C" fn write_output<F>(
    decoder: *mut Decoder,
    bitmap: *mut c_void,
    rectangle: *mut Rectangle,
) -> u32
where
    F: FnMut(&ImageInfo, &Block) -> Result<()>,
{
    // SAFETY: `decode` puts a pointer to its session in `device`, and
    // the decoder gives a valid rectangle.
    let (session, rectangle) =
        unsafe { (&mut *(*decoder).device.cast::<Session<F>>(), &*rectangle) };
    let width = rectangle.right.wrapping_sub(rectangle.left).wrapping_add(1);
    let height = rectangle.bottom.wrapping_sub(rectangle.top).wrapping_add(1);
    let size = usize::from(width) * usize::from(height) * 3;
    // SAFETY: the decoder gives an RGB888 bitmap for the rectangle.
    let rgb = unsafe { slice::from_raw_parts(bitmap.cast::<u8>(), size) };
    let block = Block {
        left: rectangle.left,
        top: rectangle.top,
        width,
        height,
        rgb,
    };
    match (session.output)(&session.info, &block) {
        Ok(()) => 1,
        Err(error) => {
            session.error = Some(error);
            0
        }
    }
}

/// Name of a `JRESULT` code.
fn result_name(code: i32) -> String {
    let name = match code {
        1 => "JDR_INTR (interrupted)",
        2 => "JDR_INP (input error)",
        3 => "JDR_MEM1 (work area too small)",
        4 => "JDR_MEM2 (input buffer too small)",
        5 => "JDR_PAR (parameter error)",
        6 => "JDR_FMT1 (data format error)",
        7 => "JDR_FMT2 (format not supported)",
        8 => "JDR_FMT3 (JPEG standard not supported, for example progressive)",
        _ => return format!("unknown code {code}"),
    };
    name.to_owned()
}
