//! Generate the 32x32 RGBA window and tray icon without bundling external image assets.

pub(super) fn icon_rgba() -> (Vec<u8>, u32, u32) {
    let size = 32usize;
    let mut rgba = vec![0u8; size * size * 4];
    let bg = [0x09u8, 0x69, 0x52, 0xFF];
    let accent = [0xACu8, 0xED, 0xD3, 0xFF];
    let fg = [0xFFu8, 0xFF, 0xFF, 0xFF];

    let set = |buf: &mut [u8], x: usize, y: usize, color: [u8; 4]| {
        if x < size && y < size {
            let idx = (y * size + x) * 4;
            buf[idx..idx + 4].copy_from_slice(&color);
        }
    };

    // Rounded square background (#096952, radius 8).
    let r = 8.0f32;
    for y in 0..size {
        for x in 0..size {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let dx = if px < r {
                r - px
            } else if px > size as f32 - r {
                px - (size as f32 - r)
            } else {
                0.0
            };
            let dy = if py < r {
                r - py
            } else if py > size as f32 - r {
                py - (size as f32 - r)
            } else {
                0.0
            };
            if dx * dx + dy * dy <= r * r {
                set(&mut rgba, x, y, bg);
            }
        }
    }

    // Subtle top and bottom sync bars (#acedd3).
    for x in 8..24 {
        set(&mut rgba, x, 6, accent);
        set(&mut rgba, x, 25, accent);
    }
    set(&mut rgba, 22, 5, accent);
    set(&mut rgba, 23, 6, accent);
    set(&mut rgba, 22, 7, accent);
    set(&mut rgba, 9, 24, accent);
    set(&mut rgba, 8, 25, accent);
    set(&mut rgba, 9, 26, accent);

    // Center white chat bubble with tail.
    for y in 11..20 {
        for x in 8..24 {
            let corner = (x == 8 || x == 23) && (y == 11 || y == 19);
            if !corner {
                set(&mut rgba, x, y, fg);
            }
        }
    }
    for x in 11..15 {
        set(&mut rgba, x, 20, fg);
    }
    for x in 11..13 {
        set(&mut rgba, x, 21, fg);
    }

    (rgba, size as u32, size as u32)
}
