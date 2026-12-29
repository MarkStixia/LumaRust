use image::{ColorType, Rgba, RgbaImage};

/// Отрендерить плоское солнце (полая окружность + 8 лучей) заданного размера
/// с 4× supersampling. Геометрия задана в 32-пространстве и масштабируется.
/// `dark_icon` = светлый таскбар -> тёмная иконка (#1B1B1B), иначе белая (#FFFFFF).
fn render_sun(size: u32, dark_icon: bool) -> RgbaImage {
    let (cr, cg, cb) = if dark_icon {
        (0x1Bu8, 0x1B, 0x1B)
    } else {
        (0xFF, 0xFF, 0xFF)
    };
    let ss = 4u32;
    let c = size as f32 / 2.0;
    let scale = size as f32 / 32.0;
    let ring_inner = 5.5 * scale;
    let ring_outer = 7.5 * scale;
    let ray_inner = 9.0 * scale;
    let ray_outer = 13.5 * scale;
    let ray_half = 1.0 * scale;
    let angles = [0.0f32, 45.0, 90.0, 135.0, 180.0, 225.0, 270.0, 315.0];
    let mut img = RgbaImage::new(size, size);
    for y in 0..size {
        for x in 0..size {
            let mut cov = 0u32;
            for sy in 0..ss {
                for sx in 0..ss {
                    let px = x as f32 + (sx as f32 + 0.5) / ss as f32;
                    let py = y as f32 + (sy as f32 + 0.5) / ss as f32;
                    let dx = px - c;
                    let dy = py - c;
                    let dist = (dx * dx + dy * dy).sqrt();
                    let mut inside = dist >= ring_inner && dist <= ring_outer;
                    if !inside {
                        for &a in &angles {
                            let r = a.to_radians();
                            let proj = dx * r.cos() + dy * r.sin();
                            let perp = (-dx * r.sin() + dy * r.cos()).abs();
                            if proj >= ray_inner && proj <= ray_outer && perp <= ray_half {
                                inside = true;
                                break;
                            }
                        }
                    }
                    if inside {
                        cov += 1;
                    }
                }
            }
            let alpha = (cov * 255 / (ss * ss)) as u8;
            let a = alpha as f32 / 255.0;
            img.put_pixel(
                x,
                y,
                Rgba([
                    (cr as f32 * a) as u8,
                    (cg as f32 * a) as u8,
                    (cb as f32 * a) as u8,
                    alpha,
                ]),
            );
        }
    }
    img
}

/// Собрать multi-size .ico (PNG-энкодинг каждого размера, Vista+ поддерживает
/// PNG-in-ICO). Возвращает путь к созданному файлу.
fn write_ico(path: &std::path::Path, sizes: &[u32]) -> Result<(), Box<dyn std::error::Error>> {
    let dir = path.parent().unwrap_or(std::path::Path::new("."));
    let mut pngs: Vec<Vec<u8>> = Vec::new();
    for &s in sizes {
        let img = render_sun(s, false);
        let tmp = dir.join(format!("lumarust_sun_{s}.png"));
        image::save_buffer(&tmp, img.as_raw(), s, s, ColorType::Rgba8)?;
        pngs.push(std::fs::read(&tmp)?);
    }

    let mut out: Vec<u8> = Vec::new();
    // ICONDIR: reserved=0, type=1 (icon), count.
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&(sizes.len() as u16).to_le_bytes());
    // ICONDIRENTRY-ы: заголовок 6 + 16*n, данные сразу после.
    let mut offset = 6usize + 16 * sizes.len();
    for (i, &s) in sizes.iter().enumerate() {
        // Размер 256 в байте хранится как 0.
        let dim = if s >= 256 { 0u8 } else { s as u8 };
        out.push(dim); // width
        out.push(dim); // height
        out.push(0); // color count (0 = truecolor)
        out.push(0); // reserved
        out.extend_from_slice(&1u16.to_le_bytes()); // planes
        out.extend_from_slice(&32u16.to_le_bytes()); // bit count
        out.extend_from_slice(&(pngs[i].len() as u32).to_le_bytes()); // bytes in res
        out.extend_from_slice(&(offset as u32).to_le_bytes()); // image offset
        offset += pngs[i].len();
    }
    for p in &pngs {
        out.extend_from_slice(p);
    }
    std::fs::write(path, out)?;
    Ok(())
}

/// Найти rc.exe (Windows SDK resource compiler). winresource спавнит его по имени,
/// поэтому если он не в PATH — кладём его каталог в PATH вручную.
fn find_rc() -> Option<std::path::PathBuf> {
    // 1) Уже в PATH.
    if let Ok(p) = std::env::var("PATH") {
        for d in p.split(';') {
            if d.is_empty() {
                continue;
            }
            let cand = std::path::Path::new(d).join("rc.exe");
            if cand.exists() {
                return Some(cand);
            }
        }
    }
    // 2) Windows Kits (самый свежий version каталог, x64).
    let kits = std::path::Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    if let Ok(entries) = std::fs::read_dir(kits) {
        let mut vers: Vec<std::path::PathBuf> =
            entries.filter_map(|e| e.ok()).map(|e| e.path()).collect();
        vers.sort();
        for v in vers.iter().rev() {
            let cand = v.join("x64").join("rc.exe");
            if cand.exists() {
                return Some(cand);
            }
        }
    }
    // 3) Visual Studio SDK.
    let vs = std::path::Path::new(r"C:\Program Files\Microsoft Visual Studio");
    if let Ok(entries) = std::fs::read_dir(vs) {
        for ed in entries.filter_map(|e| e.ok()) {
            let sdkbin = ed.path().join(r"SDK\ScopeCppSDK\vc15\SDK\bin\rc.exe");
            if sdkbin.exists() {
                return Some(sdkbin);
            }
        }
    }
    None
}

fn main() {
    slint_build::compile("ui/settings.slint").unwrap();

    if std::env::var("CARGO_CFG_TARGET_OS").unwrap() == "windows" {
        let out_dir = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
        let ico_path = out_dir.join("lumarust.ico");
        // Multi-size ICO: 16/24/32/48/256. Белый солнце (тёмный таскбар по умолчанию).
        if let Err(e) = write_ico(&ico_path, &[16, 24, 32, 48, 256]) {
            println!("cargo:warning=ico generation failed: {e}");
            return;
        }
        let mut res = winresource::WindowsResource::new();
        res.set_icon(ico_path.to_str().unwrap())
            .set("InternalName", "LumaRust.EXE")
            .set("ProductName", "LumaRust")
            .set_version_info(winresource::VersionInfo::PRODUCTVERSION, 0x000F000000000000);
        // winresource спавнит rc.exe по имени — если его нет в PATH, кладём каталог.
        if let Some(rc) = find_rc() {
            if let Some(dir) = rc.parent() {
                let cur = std::env::var("PATH").unwrap_or_default();
                std::env::set_var("PATH", format!("{};{}", dir.display(), cur));
            }
        }
        // На macOS cross-compile rc.exe может быть недоступен — не ломаем сборку.
        match res.compile() {
            Ok(()) => println!("cargo:warning=winresource compile OK (icon embedded)"),
            Err(e) => println!("cargo:warning=winresource compile failed: {e}"),
        }
    }
}
