//! The launcher entry and icons that make Quiver show up in app launchers.
//!
//! The files go under `$XDG_DATA_HOME`: `applications/<APP_ID>.desktop` and
//! the icons in `icons/hicolor`. The icons are built into the binary.
//! The PNGs are rendered from the SVGs by `assets/icons/render.sh`: 16 and
//! 32 px from `small.svg`, the rest from `dev.pinya.Quiver.svg`.

use std::io;
use std::path::{Path, PathBuf};

/// The app id: the window's Wayland app id and X11 class, the launcher
/// entry's file name and the icon name. They must match for launchers to
/// put the window under the right entry.
pub const APP_ID: &str = "dev.pinya.Quiver";

/// The app icon as SVG: the launcher entry and the empty pane show it.
pub(crate) const SVG: &[u8] = include_bytes!("../assets/icons/dev.pinya.Quiver.svg");

const PNGS: [(u32, &[u8]); 7] = [
    (16, include_bytes!("../assets/icons/16.png")),
    (32, include_bytes!("../assets/icons/32.png")),
    (48, include_bytes!("../assets/icons/48.png")),
    (64, include_bytes!("../assets/icons/64.png")),
    (128, include_bytes!("../assets/icons/128.png")),
    (256, include_bytes!("../assets/icons/256.png")),
    (512, include_bytes!("../assets/icons/512.png")),
];

/// The window icon, for X11. Wayland takes it from the launcher entry.
pub(crate) const WINDOW_ICON: &[u8] = PNGS[4].1;

/// The launcher entry for the app at `exec`.
pub fn entry(exec: &Path) -> io::Result<String> {
    Ok(format!(
        "[Desktop Entry]
Type=Application
Name=Quiver
GenericName=Tab sets
Comment=Save sets of browser tabs and open each set in one browser window
Exec={exec}
Icon={APP_ID}
StartupWMClass={APP_ID}
StartupNotify=true
Terminal=false
Categories=Network;
Keywords=tabs;browser;bookmarks;session;
",
        exec = exec_arg(exec)?,
    ))
}

/// `path` as one quoted `Exec` argument. The quoting rule escapes `"`, `` ` ``,
/// `$` and `\` with a backslash; the string escape then doubles every
/// backslash; `%` is a field code, so it is doubled too.
fn exec_arg(path: &Path) -> io::Result<String> {
    let invalid = |why: &str| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{}: {why}", path.display()),
        )
    };
    let path = path.to_str().ok_or_else(|| invalid("not UTF-8"))?;
    if path.contains(['\n', '\r']) {
        return Err(invalid("has a line break"));
    }
    let mut arg = String::from("\"");
    for c in path.chars() {
        match c {
            '"' | '`' | '$' => {
                arg.push_str("\\\\");
                arg.push(c);
            }
            '\\' => arg.push_str("\\\\\\\\"),
            '%' => arg.push_str("%%"),
            _ => arg.push(c),
        }
    }
    arg.push('"');
    Ok(arg)
}

/// Every file to install, with its contents.
fn files(data_home: &Path, exec: &Path) -> io::Result<Vec<(PathBuf, Vec<u8>)>> {
    let mut files = vec![(entry_path(data_home), entry(exec)?.into_bytes())];
    files.extend(
        icon_files(data_home)
            .zip(icon_bytes())
            .map(|(p, b)| (p, b.to_vec())),
    );
    Ok(files)
}

fn entry_path(data_home: &Path) -> PathBuf {
    data_home
        .join("applications")
        .join(format!("{APP_ID}.desktop"))
}

fn icon_files(data_home: &Path) -> impl Iterator<Item = PathBuf> {
    let hicolor = data_home.join("icons/hicolor");
    let svg = hicolor.join(format!("scalable/apps/{APP_ID}.svg"));
    let pngs = PNGS.map(|(size, _)| hicolor.join(format!("{size}x{size}/apps/{APP_ID}.png")));
    std::iter::once(svg).chain(pngs)
}

fn icon_bytes() -> impl Iterator<Item = &'static [u8]> {
    std::iter::once(SVG).chain(PNGS.map(|(_, bytes)| bytes))
}

/// Writes the launcher entry and icons for the app at `exec`, skipping files
/// that are already up to date. Returns whether anything was written.
pub fn install(data_home: &Path, exec: &Path) -> io::Result<bool> {
    let mut wrote = false;
    for (path, bytes) in files(data_home, exec)? {
        if std::fs::read(&path).is_ok_and(|old| old == bytes) {
            continue;
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&path, bytes)?;
        wrote = true;
    }
    Ok(wrote)
}

/// Removes the launcher entry and icons. Returns the files it removed.
pub fn uninstall(data_home: &Path) -> io::Result<Vec<PathBuf>> {
    let mut removed = vec![];
    for path in std::iter::once(entry_path(data_home)).chain(icon_files(data_home)) {
        match std::fs::remove_file(&path) {
            Ok(()) => removed.push(path),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    /// Width and height from a PNG's header chunk.
    fn png_size(png: &[u8]) -> (u32, u32) {
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n", "not a PNG");
        assert_eq!(&png[12..16], b"IHDR");
        let word = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
        (word(16), word(20))
    }

    #[test]
    fn each_icon_is_the_size_it_is_installed_as() {
        for (size, png) in PNGS {
            assert_eq!(png_size(png), (size, size), "{size}.png");
        }
    }

    /// The brand palette the app's theme uses: tile, opening, then the
    /// three arrows.
    fn brand() -> [(&'static str, [u8; 3]); 5] {
        use crate::theme::brand::*;

        [
            ("tile", TILE),
            ("opening", OPENING),
            ("red", RED),
            ("yellow", YELLOW),
            ("cyan", CYAN),
        ]
        .map(|(name, color)| (name, [color.r(), color.g(), color.b()]))
    }

    /// Every `#rrggbb` colour the SVG uses.
    fn svg_colours(svg: &str) -> Vec<[u8; 3]> {
        let mut colours: Vec<[u8; 3]> = svg
            .match_indices('#')
            .filter_map(|(at, _)| {
                let hex = svg.get(at + 1..at + 7)?;
                let channel = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
                Some([channel(0)?, channel(2)?, channel(4)?])
            })
            .collect();
        colours.sort();
        colours.dedup();
        colours
    }

    /// The RGB of every opaque pixel in a PNG.
    fn opaque_pixels(png: &[u8]) -> Vec<[u8; 3]> {
        let mut decoder = ::png::Decoder::new(io::Cursor::new(png));
        decoder.set_transformations(::png::Transformations::EXPAND);
        let mut reader = decoder.read_info().unwrap();
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        let frame = reader.next_frame(&mut buf).unwrap();
        let channels = frame.color_type.samples();
        buf[..frame.buffer_size()]
            .chunks(channels)
            .filter(|px| channels != 4 || px[3] == 255)
            .map(|px| [px[0], px[1], px[2]])
            .collect()
    }

    #[test]
    fn the_icon_is_drawn_in_the_brand_palette() {
        let small = include_bytes!("../assets/icons/small.svg");
        let mut brand: Vec<[u8; 3]> = brand().iter().map(|(_, rgb)| *rgb).collect();
        brand.sort();

        for (name, svg) in [("dev.pinya.Quiver.svg", SVG), ("small.svg", small)] {
            let svg = std::str::from_utf8(svg).unwrap();
            assert_eq!(svg_colours(svg), brand, "{name}");
        }
    }

    #[test]
    fn each_png_is_rendered_from_the_current_icon() {
        for (size, png) in PNGS {
            let pixels = opaque_pixels(png);
            for (name, rgb) in brand() {
                let close = |px: &[u8; 3]| px.iter().zip(rgb).all(|(a, b)| a.abs_diff(b) <= 24);
                assert!(pixels.iter().any(close), "{size}.png has no {name}");
            }
        }
    }

    fn entry_path(data: &Path) -> PathBuf {
        data.join("applications/dev.pinya.Quiver.desktop")
    }

    fn icon_paths(data: &Path) -> Vec<PathBuf> {
        let hicolor = data.join("icons/hicolor");
        let mut paths = vec![hicolor.join("scalable/apps/dev.pinya.Quiver.svg")];
        for size in [16, 32, 48, 64, 128, 256, 512] {
            paths.push(hicolor.join(format!("{size}x{size}/apps/dev.pinya.Quiver.png")));
        }
        paths
    }

    #[test]
    fn the_entry_launches_the_app_with_its_icon_and_window_class() {
        let entry = entry(Path::new("/home/me/.local/bin/quiver-app")).unwrap();

        let lines: Vec<&str> = entry.lines().collect();
        assert_eq!(lines[0], "[Desktop Entry]");
        for line in [
            "Type=Application",
            "Name=Quiver",
            "Exec=\"/home/me/.local/bin/quiver-app\"",
            "Icon=dev.pinya.Quiver",
            "StartupWMClass=dev.pinya.Quiver",
            "Terminal=false",
        ] {
            assert!(lines.contains(&line), "{line:?} missing from:\n{entry}");
        }
    }

    #[test]
    fn the_exec_path_is_quoted_and_escaped() {
        let entry = entry(Path::new("/opt/my apps/$x \"q\" `b` 100%\\quiver-app")).unwrap();

        // Quoting escapes " ` $ \ with a backslash, the string escape doubles
        // every backslash, and % becomes %%.
        let exec = r#"Exec="/opt/my apps/\\$x \\"q\\" \\`b\\` 100%%\\\\quiver-app""#;
        assert!(
            entry.lines().any(|l| l == exec),
            "{exec} missing from:\n{entry}"
        );
    }

    #[test]
    fn an_exec_path_with_a_newline_is_refused() {
        let result = entry(Path::new("/tmp/a\nb/quiver-app"));

        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn install_writes_the_entry_and_every_icon() {
        let data = tempfile::tempdir().unwrap();
        let exec = Path::new("/usr/local/bin/quiver-app");

        assert!(install(data.path(), exec).unwrap());

        assert_eq!(
            fs::read_to_string(entry_path(data.path())).unwrap(),
            entry(exec).unwrap()
        );
        for path in icon_paths(data.path()) {
            assert!(!fs::read(&path).unwrap().is_empty(), "{}", path.display());
        }
    }

    #[test]
    fn a_second_install_changes_nothing() {
        let data = tempfile::tempdir().unwrap();
        let exec = Path::new("/usr/local/bin/quiver-app");
        install(data.path(), exec).unwrap();

        assert!(!install(data.path(), exec).unwrap());
    }

    #[test]
    fn install_rewrites_an_entry_for_a_moved_app() {
        let data = tempfile::tempdir().unwrap();
        install(data.path(), Path::new("/old/quiver-app")).unwrap();

        assert!(install(data.path(), Path::new("/new/quiver-app")).unwrap());

        let text = fs::read_to_string(entry_path(data.path())).unwrap();
        assert!(text.contains("Exec=\"/new/quiver-app\""), "{text}");
    }

    #[test]
    fn uninstall_removes_only_our_files() {
        let data = tempfile::tempdir().unwrap();
        install(data.path(), Path::new("/usr/bin/quiver-app")).unwrap();
        let other = data.path().join("applications/other.desktop");
        fs::write(&other, "[Desktop Entry]\n").unwrap();

        let mut removed = uninstall(data.path()).unwrap();

        let mut expected = icon_paths(data.path());
        expected.push(entry_path(data.path()));
        removed.sort();
        expected.sort();
        assert_eq!(removed, expected);
        assert!(expected.iter().all(|p| !p.exists()));
        assert!(other.exists());
    }

    #[test]
    fn uninstall_without_an_install_removes_nothing() {
        let data = tempfile::tempdir().unwrap();

        assert_eq!(uninstall(data.path()).unwrap(), Vec::<PathBuf>::new());
    }
}
