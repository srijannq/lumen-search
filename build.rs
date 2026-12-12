use std::{env, fs, path::PathBuf, process::Command};
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let kits = PathBuf::from(env::var_os("ProgramFiles(x86)").unwrap_or_default())
        .join(r"Windows Kits\10\bin");
    let Some(rc) = fs::read_dir(kits)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path().join("x64/rc.exe"))
        .filter(|p| p.is_file())
        .max()
    else {
        return;
    };
    let mut ico = vec![0, 0, 1, 0, 1, 0, 64, 64, 0, 0, 1, 0, 32, 0];
    for v in [
        40 + 64 * 64 * 4 + 512u32,
        22,
        40,
        64,
        128,
        0x200001,
        0,
        16384,
        0,
        0,
        0,
        0,
    ] {
        ico.extend(v.to_le_bytes())
    }
    for y in (0..64).rev() {
        for x in 0..64 {
            let (u, v) = (x as f32 - 31.5, y as f32 - 31.5);
            let edge = ((u.abs() - 16.).max(0.)).hypot((v.abs() - 16.).max(0.));
            let d = ((u + 4.).hypot(v + 4.) - 14.).abs();
            let t = ((u + v) / 2.).clamp(6., 16.);
            let lens = d.min((u - t).hypot(v - t));
            let a = (15.5 - edge).clamp(0., 1.);
            let f = (3.3 - lens).clamp(0., 1.);
            let c = |b: f32| (b * (1. - f) + 250. * f) as u8;
            ico.extend([
                c(162. + v * 0.9),
                c(158. - v * 1.2),
                c(24. + u * 0.42),
                (255. * a) as u8,
            ]);
        }
    }
    ico.resize(ico.len() + 512, 0);
    fs::write(out.join("app.ico"), ico).unwrap();
    fs::write(out.join("app.rc"), "1 ICON \"app.ico\"\n").unwrap();
    if Command::new(rc)
        .current_dir(&out)
        .args(["/nologo", "app.rc"])
        .status()
        .is_ok_and(|s| s.success())
    {
        println!("cargo:rustc-link-arg={}", out.join("app.res").display())
    }
}
