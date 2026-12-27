use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::{copy_nonoverlapping, null_mut};

use windows_sys::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, GetDC, ReleaseDC, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, DIB_RGB_COLORS,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, HICON, ICONINFO};

const SIZE: i32 = 32;
const SCALE: i32 = 3;
const GLYPH_W: i32 = 3;
const GLYPH_H: i32 = 5;
const GAP: i32 = 2;

const DIGITS: [[u8; 5]; 10] = [
    [0b111, 0b101, 0b101, 0b101, 0b111],
    [0b010, 0b110, 0b010, 0b010, 0b111],
    [0b111, 0b001, 0b111, 0b100, 0b111],
    [0b111, 0b001, 0b111, 0b001, 0b111],
    [0b101, 0b101, 0b111, 0b001, 0b001],
    [0b111, 0b100, 0b111, 0b001, 0b111],
    [0b111, 0b100, 0b111, 0b101, 0b111],
    [0b111, 0b001, 0b010, 0b010, 0b010],
    [0b111, 0b101, 0b111, 0b101, 0b111],
    [0b111, 0b101, 0b111, 0b001, 0b111],
];

const DASH: [u8; 5] = [0b000, 0b000, 0b111, 0b000, 0b000];

fn glyph(c: char) -> &'static [u8; 5] {
    match c {
        '0'..='9' => &DIGITS[(c as u8 - b'0') as usize],
        _ => &DASH,
    }
}

fn rounded_rect(x: i32, y: i32, w: i32, h: i32, r: i32) -> bool {
    if x < 0 || y < 0 || x >= w || y >= h {
        return false;
    }
    let cx = x.clamp(r, w - 1 - r);
    let cy = y.clamp(r, h - 1 - r);
    let dx = x - cx;
    let dy = y - cy;
    dx * dx + dy * dy <= r * r
}

fn render_pixels(percent: Option<u8>, online: bool) -> Vec<u8> {
    let mut pixels = vec![0u8; (SIZE * SIZE * 4) as usize];

    // dark rounded background (BGRA)
    let (bg_b, bg_g, bg_r, bg_a) = if online {
        (44u8, 34u8, 26u8, 245u8)
    } else {
        (52u8, 46u8, 42u8, 220u8)
    };
    for y in 0..SIZE {
        for x in 0..SIZE {
            if rounded_rect(x, y, SIZE, SIZE, 6) {
                let idx = ((y * SIZE + x) * 4) as usize;
                pixels[idx] = bg_b;
                pixels[idx + 1] = bg_g;
                pixels[idx + 2] = bg_r;
                pixels[idx + 3] = bg_a;
            }
        }
    }

    let text = match percent {
        Some(p) => (p.min(100)).to_string(),
        None => "--".to_string(),
    };
    let n = text.chars().count() as i32;
    let glyph_w = GLYPH_W * SCALE;
    let total_w = n * glyph_w + (n - 1).max(0) * GAP;
    let start_x = (SIZE - total_w) / 2;
    let start_y = (SIZE - GLYPH_H * SCALE) / 2;

    let (fg_b, fg_g, fg_r) = if !online {
        (150u8, 150u8, 150u8)
    } else if percent.is_some_and(|p| p <= 15) {
        (90u8, 90u8, 255u8)
    } else {
        (255u8, 255u8, 255u8)
    };

    for (ci, ch) in text.chars().enumerate() {
        let g = glyph(ch);
        let gx = start_x + ci as i32 * (glyph_w + GAP);
        for row in 0..GLYPH_H {
            let bits = g[row as usize];
            for col in 0..GLYPH_W {
                if (bits >> (GLYPH_W - 1 - col)) & 1 != 0 {
                    for sy in 0..SCALE {
                        for sx in 0..SCALE {
                            let x = gx + col * SCALE + sx;
                            let y = start_y + row * SCALE + sy;
                            if x >= 0 && y >= 0 && x < SIZE && y < SIZE {
                                let idx = ((y * SIZE + x) * 4) as usize;
                                pixels[idx] = fg_b;
                                pixels[idx + 1] = fg_g;
                                pixels[idx + 2] = fg_r;
                                pixels[idx + 3] = 255;
                            }
                        }
                    }
                }
            }
        }
    }
    pixels
}

pub unsafe fn create_tray_icon(percent: Option<u8>, online: bool) -> HICON {
    let pixels = render_pixels(percent, online);

    let mut bmi: BITMAPINFO = zeroed();
    bmi.bmiHeader = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: SIZE,
        biHeight: -SIZE,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB,
        biSizeImage: 0,
        biXPelsPerMeter: 0,
        biYPelsPerMeter: 0,
        biClrUsed: 0,
        biClrImportant: 0,
    };

    let hdc = GetDC(null_mut());
    let mut bits: *mut c_void = null_mut();
    let color = CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    let mask_bits = [0u8; (SIZE * SIZE / 8) as usize];
    let mask = CreateBitmap(
        SIZE,
        SIZE,
        1,
        1,
        mask_bits.as_ptr() as *const c_void,
    );

    let mut icon: HICON = null_mut();
    if !color.is_null() && !bits.is_null() && !mask.is_null() {
        copy_nonoverlapping(pixels.as_ptr(), bits as *mut u8, pixels.len());
        let info = ICONINFO {
            fIcon: 1,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color,
        };
        icon = CreateIconIndirect(&info);
    }

    if !color.is_null() {
        DeleteObject(color);
    }
    if !mask.is_null() {
        DeleteObject(mask);
    }
    ReleaseDC(null_mut(), hdc);
    icon
}
