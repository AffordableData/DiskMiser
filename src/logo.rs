// Shared by the native window and the Windows executable resource.
pub fn pixels() -> Vec<u8> {
    let mut rgba = Vec::with_capacity(64 * 64 * 4);
    for y in 0..64 {
        for x in 0..64 {
            let dx = x - i32::clamp(x, 13, 50);
            let dy = y - i32::clamp(y, 13, 50);
            let c = if dx * dx + dy * dy > 169 {
                [0, 0, 0, 0]
            } else if (10..54).contains(&y) && (10..30).contains(&x) {
                [255, 255, 255, 255]
            } else if (35..54).contains(&x) && (10..29).contains(&y) {
                [252, 186, 100, 255]
            } else if (35..54).contains(&x) && (34..54).contains(&y) {
                [85, 201, 188, 255]
            } else {
                [0, 105, 103, 255]
            };
            rgba.extend(c);
        }
    }
    rgba
}
