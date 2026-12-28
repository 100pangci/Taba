//! Original Taba tab-folder mark. Generate every ICO size from the same geometry, without a font.
use std::{env, fs, path::PathBuf};

fn color(x: f64, y: f64) -> Option<[u32; 3]> {
    let rounded = |x0: f64, y0: f64, w: f64, h: f64, r: f64| {
        let dx = x - x.clamp(x0 + r, x0 + w - r);
        let dy = y - y.clamp(y0 + r, y0 + h - r);
        dx * dx + dy * dy <= r * r
    };
    if rounded(7.0, 10.0, 18.0, 4.0, 0.8) || rounded(13.8, 12.0, 4.4, 13.0, 0.8) {
        return Some([255, 255, 255]);
    }
    if rounded(1.0, 6.0, 30.0, 23.5, 3.0) {
        if x < 3.0 || y > 27.5 {
            return Some([15, 56, 107]);
        }
        return Some([24, 118 - (y * 1.5) as u32, 205 - (y * 1.8) as u32]);
    }
    if rounded(2.0, 2.0, 13.0, 8.0, 2.0) || rounded(11.0, 4.0, 19.0, 8.0, 1.5) {
        return Some([254, 178, 51]);
    }
    None
}

fn dib(size: u32) -> Vec<u8> {
    let pixels = size * size * 4;
    let mask = size.div_ceil(32) * 4 * size;
    let mut bytes = Vec::new();
    for n in [
        40,
        size,
        2 * size,
        0x0020_0001,
        0,
        pixels + mask,
        0,
        0,
        0,
        0,
    ] {
        bytes.extend(n.to_le_bytes());
    }
    let mut and_mask = vec![0u8; mask as usize];
    for y in (0..size).rev() {
        for x in 0..size {
            let mut sum = [0u32; 3];
            let mut count = 0;
            for j in 0..4 {
                for i in 0..4 {
                    let coord = |v: u32| (v as f64 + 0.5) * 8.0 / size as f64;
                    if let Some(rgb) = color(coord(4 * x + i), coord(4 * y + j)) {
                        count += 1;
                        for k in 0..3 {
                            sum[k] += rgb[k];
                        }
                    }
                }
            }
            if count == 0 {
                and_mask[((size - 1 - y) * size.div_ceil(32) * 4 + x / 8) as usize] |=
                    0x80 >> (x % 8);
            }
            for n in sum.into_iter().rev() {
                bytes.push((n / count.max(1)) as u8);
            }
            bytes.push(((count * 255 + 8) / 16) as u8);
        }
    }
    bytes.extend(and_mask);
    bytes
}

fn icon() -> Vec<u8> {
    let sizes = [16u32, 20, 24, 32, 40, 48, 64, 96, 128];
    let mut output = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    let mut pixels = Vec::new();
    for size in sizes {
        let bitmap = dib(size);
        let offset = 6 + 16 * sizes.len() + pixels.len();
        output.extend([size as u8, size as u8, 0, 0, 1, 0, 32, 0]);
        output.extend((bitmap.len() as u32).to_le_bytes());
        output.extend((offset as u32).to_le_bytes());
        pixels.extend(bitmap);
    }
    output.extend(pixels);
    output
}

pub fn embed(name: &str, description: &str) {
    println!("cargo:rerun-if-changed=../../build/windows.rs");
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_OS").unwrap() != "windows" {
        return;
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let rc = out.join("taba.rc");
    fs::write(out.join("taba.ico"), icon()).unwrap();
    let version = env::var("CARGO_PKG_VERSION").unwrap();
    let numeric = version.split('-').next().unwrap().replace('.', ",");
    let script = format!(
        r#"
1 ICON "taba.ico"
1 VERSIONINFO
FILEVERSION {numeric},0
PRODUCTVERSION {numeric},0
FILEFLAGSMASK 0x3fL
FILEFLAGS 0
FILEOS 0x40004L
FILETYPE 1
FILESUBTYPE 0
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "080404B0"
    BEGIN
      VALUE "FileDescription", "Taba · {description}\0"
      VALUE "FileVersion", "{version}\0"
      VALUE "InternalName", "{name}\0"
      VALUE "OriginalFilename", "{name}.exe\0"
      VALUE "ProductName", "Taba\0"
      VALUE "ProductVersion", "{version}\0"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x0804, 1200
  END
END
"#
    );
    // rc.exe otherwise interprets UTF-8 as the local ANSI code page.
    let utf16 = std::iter::once(0xfeff)
        .chain(script.encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect::<Vec<_>>();
    fs::write(&rc, utf16).unwrap();
    embed_resource::compile(&rc, embed_resource::ParamsIncludeDirs([&out]))
        .manifest_required()
        .expect("Windows SDK resource compiler");
}
