//! Generate original Ferrum icon surfaces and a Windows executable resource.
use std::{env, fs, path::PathBuf, process::Command};

fn rgba(size: usize) -> Vec<u8> {
    let mut pixels = Vec::new();
    for y in 0..size {
        for x in 0..size {
            let u = ((x * 2 + 1) as f64 / size as f64) - 1.;
            let v = ((y * 2 + 1) as f64 / size as f64) - 1.;
            let edge = u.abs().max(0.5 * u.abs() + 0.866 * v.abs());
            let f = (-0.34..0.32).contains(&u) && (-0.43..-0.24).contains(&v)
                || (-0.34..0.19).contains(&u) && (-0.07..0.11).contains(&v)
                || (-0.34..-0.14).contains(&u) && (-0.43..0.43).contains(&v);
            let color = if edge > 0.85 {
                [0, 0, 0, 0]
            } else if edge > 0.71 {
                if u > 0. && v > 0. {
                    [45, 212, 191, 255]
                } else {
                    [249, 115, 22, 255]
                }
            } else if f {
                [245, 248, 255, 255]
            } else {
                [12, 16, 22, 255]
            };
            pixels.extend(color);
        }
    }
    pixels
}
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if env::var_os("CARGO_FEATURE_GUI").is_none() {
        return;
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(out.join("icon.rgba"), rgba(64)).unwrap();
    let sizes = [16usize, 24, 32, 48, 64];
    let mut ico = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    let mut body = Vec::new();
    for n in sizes {
        let bytes = n * n * 4;
        let mask = n.div_ceil(32) * 4 * n;
        ico.extend([n as u8, n as u8, 0, 0, 1, 0, 32, 0]);
        ico.extend(((40 + bytes + mask) as u32).to_le_bytes());
        ico.extend(((6 + 16 * sizes.len() + body.len()) as u32).to_le_bytes());
        for field in [40, n, 2 * n, 0x200001, 0, bytes, 0, 0, 0, 0] {
            body.extend((field as u32).to_le_bytes());
        }
        for row in rgba(n).chunks_exact(n * 4).rev() {
            for p in row.as_chunks::<4>().0 {
                body.extend([p[2], p[1], p[0], p[3]])
            }
        }
        body.resize(body.len() + mask, 0);
    }
    ico.extend(body);
    fs::write(out.join("ferrum.ico"), ico).unwrap();
    fs::write(out.join("ferrum.rc"), "1 ICON \"ferrum.ico\"\n").unwrap();
    let rc = Command::new("rc.exe")
        .current_dir(&out)
        .args(["/nologo", "/fo", "ferrum.res", "ferrum.rc"])
        .status()
        .expect("Windows SDK resource compiler required, use dev.cmd");
    assert!(rc.success(), "icon build failed");
    println!(
        "cargo:rustc-link-arg-bin=ferrum-core={}",
        out.join("ferrum.res").display()
    );
}
