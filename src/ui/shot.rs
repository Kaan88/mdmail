//! The automation channel's `screenshot PATH`: the frame the window just drew, written as a PNG.
//! The host draws into a premultiplied BGRA bitmap (`mdshared_text::Bitmap`, the painter's
//! `bmp`), written opaque.

/// Where a `screenshot PATH` may write: a `.png` file under the profile's folder (`config`) or
/// under the folder `MDMAIL_SHOTS_DIR` names (`shots`), with no `..` in the path. The answer
/// is the path to write, or why not. The automation channel listens on localhost only, but a
/// line must still not be able to put a file anywhere the user can write.
pub fn allowed_path(path: &str, config: &std::path::Path, shots: Option<&std::path::Path>) -> Result<std::path::PathBuf, String> {
    use std::path::{Component, Path};
    let p = Path::new(path.trim());
    if !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")) { return Err("a screenshot is a .png file".into()); }
    if !p.is_absolute() { return Err("give the screenshot's full path".into()); }
    if p.components().any(|c| matches!(c, Component::ParentDir)) { return Err("no .. in a screenshot's path".into()); }
    // the folder the file lands in, with links resolved: a link under the allowed folder that
    // points elsewhere does not carry the file out
    // the file itself may be a link (to somewhere else, or to a file to overwrite)
    if std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink()) { return Err("a screenshot's file may not be a link".into()); }
    let real = resolve(p);
    let under = |root: &Path| !root.as_os_str().is_empty() && root.is_absolute() && p.starts_with(root) && real.starts_with(resolve(root));
    if under(config) || shots.is_some_and(under) { Ok(p.to_path_buf()) } else {
        Err(format!("screenshots go under {} or MDMAIL_SHOTS_DIR", config.display()))
    }
}

/// `p` with its parent folder (the longest part that exists) made real: links followed, `\?\` and
/// short names settled. A path with nothing existing keeps its spelling.
fn resolve(p: &std::path::Path) -> std::path::PathBuf {
    let mut rest = Vec::new();
    let mut at = p;
    loop {
        if let Ok(real) = std::fs::canonicalize(at) {
            let mut out = real;
            for part in rest.iter().rev() { out.push(part); }
            return out;
        }
        match (at.parent(), at.file_name()) {
            (Some(up), Some(name)) => { rest.push(name.to_os_string()); at = up; }
            _ => return p.to_path_buf(),
        }
    }
}

/// `allowed_path` with this process's folders.
pub fn check(path: &str) -> Result<std::path::PathBuf, String> {
    let shots = std::env::var_os("MDMAIL_SHOTS_DIR").map(std::path::PathBuf::from);
    allowed_path(path, &crate::config_dir(), shots.as_deref())
}

/// Writes `w` x `h` premultiplied BGRA pixels to `path` as an opaque RGBA PNG.
pub fn write_png(path: &std::path::Path, w: u32, h: u32, bgra: &[u8]) -> Result<(), String> {
    let need = (w as usize).checked_mul(h as usize).and_then(|n| n.checked_mul(4)).ok_or("too large")?;
    if w == 0 || h == 0 || bgra.len() < need { return Err(format!("no frame ({w} x {h}, {} bytes)", bgra.len())); }
    let mut rgba = Vec::with_capacity(need);
    for px in bgra[..need].chunks_exact(4) {
        rgba.extend_from_slice(&[px[2], px[1], px[0], 255]);
    }
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(&rgba).map_err(|e| e.to_string())?;
    writer.finish().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_round_trips_as_opaque_rgba() {
        let dir = crate::platform::config_dir().join("shot-test");
        let path = dir.join("one.png");
        // two pixels: blue (BGRA 255,0,0) and a keyed chrome pixel (alpha 1)
        let bgra = [255, 0, 0, 255, 10, 20, 30, 1];
        write_png(&path, 2, 1, &bgra).unwrap();
        let dec = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&path).unwrap()));
        let mut r = dec.read_info().unwrap();
        let mut buf = vec![0; r.output_buffer_size().expect("frame size fits in memory")];
        let info = r.next_frame(&mut buf).unwrap();
        assert_eq!((info.width, info.height), (2, 1));
        assert_eq!(&buf[..8], &[0, 0, 255, 255, 30, 20, 10, 255]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_short_buffer_is_refused() {
        let p = std::path::Path::new("unused.png");
        assert!(write_png(p, 2, 2, &[0; 8]).is_err());
        assert!(write_png(p, 0, 0, &[]).is_err());
        assert!(!p.exists());
    }

    #[test]
    fn a_link_under_the_allowed_folder_does_not_lead_out() {
        let base = crate::platform::config_dir().join("shot-link-test");
        let (cfg, out) = (base.join("cfg"), base.join("out"));
        std::fs::create_dir_all(&cfg).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        assert!(allowed_path(cfg.join("new").join("a.png").to_str().unwrap(), &cfg, None).is_ok(), "a folder not made yet is fine");
        // a directory link needs a privilege on Windows: without it the check cannot be run here
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_dir(&out, cfg.join("lnk")).is_ok();
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&out, cfg.join("lnk")).is_ok();
        if linked {
            assert!(allowed_path(cfg.join("lnk").join("a.png").to_str().unwrap(), &cfg, None).is_err());
        }
        // a link as the file itself
        #[cfg(windows)]
        let flink = std::os::windows::fs::symlink_file(out.join("x.png"), cfg.join("f.png")).is_ok();
        #[cfg(unix)]
        let flink = std::os::unix::fs::symlink(out.join("x.png"), cfg.join("f.png")).is_ok();
        if flink {
            assert!(allowed_path(cfg.join("f.png").to_str().unwrap(), &cfg, None).is_err());
        }
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    #[cfg(windows)] // Windows drive-letter paths
    fn a_screenshot_goes_only_where_it_may() {
        let cfg = std::path::Path::new(r"C:\p\mdmail-test");
        let shots = std::path::Path::new(r"C:\shots");
        assert!(allowed_path(r"C:\p\mdmail-test\a.png", cfg, None).is_ok());
        assert!(allowed_path(r"C:\shots\x\b.PNG", cfg, Some(shots)).is_ok());
        assert!(allowed_path(r"C:\shots\b.png", cfg, None).is_err(), "no shots folder set");
        assert!(allowed_path(r"C:\p\mdmail-test\a.exe", cfg, None).is_err(), "not a picture");
        assert!(allowed_path(r"C:\p\mdmail-test\..\..\Windows\a.png", cfg, None).is_err());
        assert!(allowed_path(r"C:\Users\me\Desktop\a.png", cfg, Some(shots)).is_err());
        assert!(allowed_path("a.png", cfg, None).is_err(), "relative");
        assert!(allowed_path(r"C:\p\mdmail-testing\a.png", cfg, None).is_err(), "a sibling that starts alike");
    }
}
