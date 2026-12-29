// Copyright (C) 2026 Koimsurai
// SPDX-License-Identifier: AGPL-3.0-only
// Additional terms under section 7 of the license: see NOTICE.

//! Exact Windows folder paths. Only the configuration is read, never the paths it names.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, SystemTime};

use arke_core::Entry;
use gpui::App;
use parking_lot::RwLock;
use rust_i18n::t;
use serde_json::{Value, json};

#[derive(Default, PartialEq, Eq)]
struct Rules(HashMap<String, Colors>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Colors {
    pub(crate) icon: u32,
    pub(crate) background: Option<u32>,
}

static RULES: LazyLock<RwLock<Rules>> = LazyLock::new(RwLock::default);

pub(crate) const PRESETS: &[(&str, u32)] = &[
    ("folder_colors.red", 0xef4444),
    ("folder_colors.orange", 0xf97316),
    ("folder_colors.gold", 0xeab308),
    ("folder_colors.green", 0x22c55e),
    ("folder_colors.teal", 0x14b8a6),
    ("folder_colors.blue", 0x3b82f6),
    ("folder_colors.purple", 0x8b5cf6),
    ("folder_colors.pink", 0xec4899),
    ("folder_colors.gray", 0x64748b),
];

pub(crate) const HIGHLIGHTS: &[(&str, u8)] = &[
    ("folder_colors.off", 0),
    ("folder_colors.light", 0x1a),
    ("folder_colors.standard", 0x26),
    ("folder_colors.strong", 0x40),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Icon(u32),
    Highlight(u8),
    Reset,
}

impl Colors {
    pub(crate) fn alpha(self) -> u8 {
        self.background.unwrap_or(0) as u8
    }
}

impl Action {
    pub(crate) fn apply(self, old: Option<Colors>) -> Option<Colors> {
        let (icon, alpha) = match self {
            Self::Icon(rgb) => (rgb, old.map_or(0, Colors::alpha)),
            Self::Highlight(0) if old.is_none() => return None,
            Self::Highlight(alpha) => (old.map_or(0x3b82f6, |c| c.icon), alpha),
            Self::Reset => return None,
        };
        Some(Colors {
            icon,
            background: (alpha != 0).then_some((icon << 8) | u32::from(alpha)),
        })
    }
}

/// Use Arke's resolved paths and entry kinds, never stat a potentially remote target.
pub(crate) fn target(items: &[(PathBuf, bool)]) -> Option<&Path> {
    let [(path, true)] = items else {
        return None;
    };
    if arke_core::site::off_disk(path) {
        return None;
    }
    key(path.to_str()?)?;
    Some(path)
}

fn key(path: &str) -> Option<String> {
    let path = path.replace('/', "\\");
    let tail = if let Some(unc) = path.strip_prefix(r"\\") {
        let (server, share) = unc.split_once('\\')?;
        if matches!(server, "" | "." | ".." | "?") || share.is_empty() || share.starts_with('\\') {
            return None;
        }
        unc
    } else {
        let [drive, b':', b'\\', ..] = path.as_bytes() else {
            return None;
        };
        if !drive.is_ascii_alphabetic() {
            return None;
        }
        &path[3..]
    };
    if tail.contains([':', '*', '?', '"', '<', '>', '|'])
        || tail.chars().any(char::is_control)
        || tail.split('\\').any(|part| matches!(part, "." | ".."))
    {
        return None;
    }
    Some(path.trim_end_matches('\\').to_lowercase())
}

fn hex_color(value: &Value, field: &str, digits: usize) -> Option<u32> {
    let hex = value.get(field)?.as_str()?.strip_prefix('#')?;
    if hex.len() != digits || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

fn rule(value: &Value) -> Option<(String, Colors)> {
    let path = key(value.get("path")?.as_str()?)?;
    let colors = Colors {
        icon: hex_color(value, "icon", 6)?,
        background: hex_color(value, "background", 8),
    };
    Some((path, colors))
}

impl Rules {
    #[cfg(test)]
    fn parse(text: &str) -> Self {
        document(text, arke_lang::FALLBACK)
            .map(|doc| Self::from_doc(&doc))
            .unwrap_or_default()
    }

    fn from_doc(doc: &Value) -> Self {
        let rows = doc["rules"].as_array().unwrap();
        Self(rows.iter().filter_map(rule).collect())
    }

    fn color(&self, path: &Path) -> Option<Colors> {
        if self.0.is_empty() {
            return None;
        }
        self.0.get(&key(path.to_str()?)?).copied()
    }

    fn item(&self, root: &Path, entry: &Entry) -> Option<Colors> {
        if !entry.is_dir_like() {
            return None;
        }
        // A whole-PC search has an empty root and absolute names; other hits can be nested.
        self.color(&root.join(&*entry.name))
    }
}

pub(crate) fn current(path: &Path) -> Option<Colors> {
    RULES.read().color(path)
}

pub(crate) fn folder(path: &Path) -> Option<u32> {
    current(path).map(|colors| colors.icon)
}

pub(crate) fn items(
    root: Option<&Path>,
    entries: &[Entry],
    indices: impl Iterator<Item = usize>,
) -> Vec<Option<Colors>> {
    let rules = RULES.read();
    let Some(root) = root.filter(|_| !rules.0.is_empty()) else {
        return Vec::new();
    };
    indices
        .map(|ix| entries.get(ix).and_then(|entry| rules.item(root, entry)))
        .collect()
}

fn document(text: &str, locale: &str) -> io::Result<Value> {
    let doc: Value = serde_json::from_str(text.strip_prefix('\u{feff}').unwrap_or(text))?;
    if !doc["rules"].is_array() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            t!("folder_colors.rules", locale = locale).into_owned(),
        ));
    }
    Ok(doc)
}

fn checked_rule(ix: usize, row: &Value, locale: &str) -> io::Result<(String, Colors)> {
    let n = ix + 1;
    let (id, colors) = rule(row).ok_or_else(|| {
        io::Error::other(t!("folder_colors.invalid_rule", locale = locale, n = n).into_owned())
    })?;
    if row.get("background").is_some() && colors.background.is_none() {
        return Err(io::Error::other(
            t!("folder_colors.invalid_background", locale = locale, n = n).into_owned(),
        ));
    }
    Ok((id, colors))
}

fn save(file: &Path, path: &Path, action: Action, locale: &str) -> io::Result<Rules> {
    let name = path.to_str().ok_or_else(|| {
        io::Error::other(t!("folder_colors.encoding", locale = locale).into_owned())
    })?;
    let wanted = key(name)
        .ok_or_else(|| io::Error::other(t!("folder_colors.path", locale = locale).into_owned()))?;
    let mut doc = match fs::read_to_string(file) {
        Ok(text) => document(&text, locale)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => json!({"rules":[]}),
        Err(e) => return Err(e),
    };
    let rows = doc["rules"].as_array_mut().unwrap();
    let mut merged = json!({});
    let mut old = None;
    let mut at = rows.len();
    for (ix, row) in rows.iter().enumerate() {
        let (id, colors) = checked_rule(ix, row, locale)?;
        if id == wanted {
            at = at.min(ix);
            old = Some(colors);
            merged
                .as_object_mut()
                .unwrap()
                .extend(row.as_object().unwrap().clone());
        }
    }
    let next = action.apply(old);
    if next.is_none() && old.is_none() {
        return Ok(Rules::from_doc(&doc));
    }
    rows.retain(|row| row["path"].as_str().and_then(key).as_ref() != Some(&wanted));
    if let Some(colors) = next {
        merged["path"] = json!(name);
        merged["icon"] = json!(format!("#{:06X}", colors.icon));
        if let Some(bg) = colors.background {
            merged["background"] = json!(format!("#{bg:08X}"));
        } else {
            merged.as_object_mut().unwrap().remove("background");
        }
        rows.insert(at, merged);
    }
    replace(file, &serde_json::to_vec_pretty(&doc)?, locale)?;
    Ok(Rules::from_doc(&doc))
}

fn replace(file: &Path, bytes: &[u8], locale: &str) -> io::Result<()> {
    // create_new prevents following an existing temporary file. On Windows std::fs::rename
    // uses MoveFileExW with REPLACE_EXISTING; never unlink the old file first.
    for n in 0..100 {
        let tmp = file.with_file_name(format!(".folder-colors.{}.{n}.tmp", std::process::id()));
        let mut out = match fs::File::create_new(&tmp) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            result => result?,
        };
        let result = out.write_all(bytes).and_then(|()| out.sync_all());
        drop(out);
        let result = result.and_then(|()| fs::rename(&tmp, file));
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        return result;
    }
    Err(io::Error::other(
        t!("folder_colors.temporary", locale = locale).into_owned(),
    ))
}

#[derive(Default)]
struct Watch {
    stamp: Option<(SystemTime, u64)>,
    loaded: bool,
}

impl Watch {
    fn reload(&mut self, file: &Path) -> io::Result<Option<Rules>> {
        let meta = match fs::metadata(file) {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                self.stamp = None;
                return Ok(std::mem::take(&mut self.loaded).then(Rules::default));
            }
            Err(e) => return Err(e),
        };
        let stamp = (meta.modified()?, meta.len());
        if self.stamp == Some(stamp) {
            return Ok(None);
        }
        let text = fs::read_to_string(file)?;
        self.stamp = Some(stamp);
        let locale = rust_i18n::locale();
        let doc = document(&text, &locale)?;
        // Keep the original tolerant first load for existing hand-written configs.
        // Once loaded, never replace working colors with a half-written set of rows.
        let next = if self.loaded {
            let rows = doc["rules"].as_array().unwrap();
            Rules(
                rows.iter()
                    .enumerate()
                    .map(|(i, row)| checked_rule(i, row, &locale))
                    .collect::<io::Result<_>>()?,
            )
        } else {
            Rules::from_doc(&doc)
        };
        self.loaded = true;
        Ok(Some(next))
    }
}

struct Edit {
    // The worker outlives language changes. Use the submitting UI's locale for both errors.
    locale: String,
    path: PathBuf,
    action: Action,
    events: flume::Sender<crate::explorer::AppEvent>,
}

struct Queue(flume::Sender<Edit>);
impl gpui::Global for Queue {}

/// Capture this test app's submissions without starting a worker or publishing rules.
#[cfg(test)]
pub(crate) fn capture_edits(cx: &mut App) -> impl Fn() -> Option<(PathBuf, Action)> + use<> {
    let (tx, rx) = flume::unbounded();
    cx.set_global(Queue(tx));
    move || rx.try_recv().ok().map(|edit| (edit.path, edit.action))
}

pub(crate) fn submit(
    path: &Path,
    action: Action,
    events: &flume::Sender<crate::explorer::AppEvent>,
    cx: &App,
) {
    let edit = Edit {
        locale: rust_i18n::locale().to_string(),
        path: path.to_owned(),
        action,
        events: events.clone(),
    };
    if !cx
        .try_global::<Queue>()
        .is_some_and(|q| q.0.send(edit).is_ok())
    {
        let message = t!("folder_colors.service").into_owned();
        let _ = events.send(crate::explorer::AppEvent::Notice(Err(message)));
    }
}

pub(crate) fn init(cx: &mut App) {
    let (tx, rx) = flume::unbounded::<Edit>();
    let (changed, updates) = flume::bounded(1);
    cx.set_global(Queue(tx));
    cx.spawn(async move |cx| {
        while updates.recv_async().await.is_ok() {
            cx.update(|cx| cx.refresh_windows());
        }
    })
    .detach();
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let file = exe.with_file_name("folder-colors.json");
    let worker = std::thread::Builder::new()
        .name("folder-colors".into())
        .spawn(move || run(&file, &rx, &changed));
    if let Err(e) = worker {
        log::error!("folder-colors: {e}");
    }
}

// One writer for all windows. Only this thread touches the file or publishes new rules.
fn run(file: &Path, rx: &flume::Receiver<Edit>, changed: &flume::Sender<()>) {
    let mut watch = Watch::default();
    let publish = |next: Rules| {
        if *RULES.read() != next {
            let previous = std::mem::replace(&mut *RULES.write(), next);
            let _ = changed.try_send(());
            drop(previous);
        }
    };
    if let Ok(Some(next)) = watch.reload(file) {
        publish(next);
    }
    loop {
        match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(edit) => match save(file, &edit.path, edit.action, &edit.locale) {
                Ok(next) => {
                    publish(next);
                    watch.loaded = true;
                    watch.stamp = None;
                }
                Err(e) => {
                    let message = save_error(&edit.locale, file, &e);
                    let _ = edit.events.send(crate::explorer::AppEvent::Notice(Err(message)));
                }
            },
            Err(flume::RecvTimeoutError::Timeout) => {
                if let Ok(Some(next)) = watch.reload(file) {
                    publish(next);
                }
            }
            Err(flume::RecvTimeoutError::Disconnected) => break,
        }
    }
}

fn save_error(locale: &str, file: &Path, error: &io::Error) -> String {
    t!("folder_colors.save", locale = locale, file = file.display(), error = error).into_owned()
}

#[cfg(test)]
mod tests {
    use arke_core::EntryKind;

    use super::*;

    fn save(file: &Path, path: &Path, action: Action) -> io::Result<Rules> {
        super::save(file, path, action, arke_lang::FALLBACK)
    }

    #[test]
    fn folder_colors_all_locales_have_complete_templates() {
        use rust_i18n::Backend as _;

        let mut keys = vec![
            ("folder_colors.title", ""),
            ("folder_colors.custom_color", "rgb"),
            ("folder_colors.custom_highlight", "percent"),
            ("folder_colors.reset", ""),
            ("folder_colors.rules", ""),
            ("folder_colors.invalid_rule", "n"),
            ("folder_colors.invalid_background", "n"),
            ("folder_colors.encoding", ""),
            ("folder_colors.path", ""),
            ("folder_colors.temporary", ""),
            ("folder_colors.service", ""),
            ("folder_colors.save", "error file"),
        ];
        keys.extend(PRESETS.iter().map(|&(key, _)| (key, "")));
        keys.extend(HIGHLIGHTS.iter().map(|&(key, _)| (key, "")));
        for locale in arke_lang::codes() {
            for &(key, expected) in &keys {
                // Direct lookup: an English fallback would hide missing translations.
                let text = crate::texts::Packed
                    .translate(locale, key)
                    .unwrap_or_else(|| panic!("missing {locale} {key}"));
                assert!(!text.trim().is_empty() && text != key, "{locale} {key}");
                let mut fields: Vec<_> = text
                    .split("%{")
                    .skip(1)
                    .map(|part| part.split_once('}').unwrap().0)
                    .collect();
                fields.sort_unstable();
                assert_eq!(fields.join(" "), expected, "{locale} {key}");
            }
        }
    }

    #[test]
    fn folder_colors_explicit_locales_interpolate_menu_and_save_errors() {
        for (locale, title, rule) in [
            ("en", "Folder colors", "Invalid path or icon in rule 12"),
            ("zh-CN", "文件夹配色", "第 12 条规则的路径或图标无效"),
            (
                "de",
                "Ordnerfarben",
                "Ungültiger Pfad oder ungültiges Symbol in Regel 12",
            ),
        ] {
            assert_eq!(t!("folder_colors.title", locale = locale), title);
            let color = t!("folder_colors.custom_color", locale = locale, rgb = "00ABCD");
            let highlight = t!(
                "folder_colors.custom_highlight",
                locale = locale,
                percent = "21.6"
            );
            assert!(color.contains("#00ABCD"));
            assert!(highlight.contains("21.6") && highlight.contains('%'));
            let error = checked_rule(11, &Value::Null, locale).unwrap_err();
            assert_eq!(error.to_string(), rule);
            let message = save_error(locale, Path::new("folder-colors.json"), &error);
            assert!(message.contains("folder-colors.json") && message.contains(rule));
            assert!(!message.contains("%{"));
        }
    }

    #[test]
    fn only_one_disk_directory_can_be_the_target() {
        let folder = (PathBuf::from("D:/root/hit"), true);
        let file = (PathBuf::from("D:/root/file"), false);
        assert_eq!(target(std::slice::from_ref(&folder)), Some(folder.0.as_path()));
        assert!(target(&[]).is_none());
        assert!(target(std::slice::from_ref(&file)).is_none());
        assert!(target(&[folder.clone(), file]).is_none());
        assert!(target(&[folder.clone(), folder]).is_none());
        for virtual_path in ["archive://D:/a.zip/b", "sftp://host/a", "shell:Home", "hit"] {
            assert!(target(&[(virtual_path.into(), true)]).is_none());
        }
        assert!(target(&[(r"\\host\share\folder".into(), true)]).is_some());
    }

    #[test]
    fn actions_reuse_alpha_and_respect_off() {
        assert!(PRESETS.len() >= 8);
        let blue = Action::Highlight(0x26).apply(None).unwrap();
        assert_eq!(blue.background, Some(0x3b82f626));
        let orange = Action::Icon(0xf97316).apply(Some(blue)).unwrap();
        assert_eq!(orange.background, Some(0xf9731626));
        let off = Action::Highlight(0).apply(Some(orange)).unwrap();
        assert_eq!(off.icon, orange.icon);
        assert_eq!(off.background, None);
        assert_eq!(Action::Highlight(0).apply(None), None);
        for &(_, rgb) in PRESETS {
            let next = Action::Icon(rgb).apply(Some(off)).unwrap();
            assert_eq!(next.background, None);
            for &(_, alpha) in HIGHLIGHTS {
                let tinted = Action::Highlight(alpha).apply(Some(next)).unwrap();
                assert_eq!(tinted.icon, rgb);
                assert_eq!(tinted.alpha(), alpha);
            }
        }
    }

    #[test]
    fn save_rereads_merges_duplicates_and_resets_only_this_folder() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("folder-colors.json");
        let path = Path::new("D:/Example");
        save(&file, path, Action::Icon(0x123456)).unwrap();
        let mut watch = Watch::default();
        let initial = watch.reload(&file).unwrap().unwrap();
        assert_eq!(initial.color(path).unwrap().icon, 0x123456);
        assert!(watch.reload(&file).unwrap().is_none());

        // The editor changed alpha and added another folder after the menu opened.
        let other = json!({"path":"D:/Example/child","icon":"#112233","custom":[1,2]});
        let edited = json!({"version":42,"rules":[
            {"path":"D:/example","icon":"#111111","first":true},
            other,
            {"path":"d:\\EXAMPLE\\","icon":"#222222","background":"#12345637","last":true}
        ]});
        fs::write(&file, format!("\u{feff}{edited}")).unwrap();
        save(&file, path, Action::Icon(0x654321)).unwrap();
        let loaded = watch.reload(&file).unwrap().unwrap();
        assert_eq!(loaded.color(path).unwrap().background, Some(0x65432137));
        let read = || document(&fs::read_to_string(&file).unwrap(), arke_lang::FALLBACK).unwrap();
        let doc = read();
        assert_eq!(doc["rules"].as_array().unwrap().len(), 2);
        assert_eq!(doc["rules"][0]["first"], true);
        assert_eq!(doc["rules"][0]["last"], true);
        assert_eq!(doc["rules"][1], other);
        save(&file, path, Action::Highlight(0)).unwrap();
        assert!(read()["rules"][0].get("background").is_none());
        save(&file, path, Action::Reset).unwrap();
        assert_eq!(read(), json!({"version":42,"rules":[other]}));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn invalid_edits_preserve_disk_and_last_good_then_recover() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("folder-colors.json");
        let path = Path::new("D:/A");
        let mut watch = Watch::default();
        assert!(watch.reload(&file).unwrap().is_none());
        save(&file, path, Action::Highlight(0x40)).unwrap();
        let mut active = watch.reload(&file).unwrap().unwrap();
        for bad in [
            "{",
            "null",
            "{}",
            r#"{"rules":"oops"}"#,
            r#"{"rules":[null]}"#,
            r##"{"rules":[{"path":"D:/A","icon":"#010203","background":"#12"}]}"##,
        ] {
            fs::write(&file, bad).unwrap();
            if let Ok(Some(next)) = watch.reload(&file) {
                active = next;
            }
            assert_eq!(active.color(path).unwrap().alpha(), 0x40);
            assert!(save(&file, path, Action::Reset).is_err());
            assert_eq!(fs::read_to_string(&file).unwrap(), bad);
        }
        fs::write(&file, r##"{"rules":[{"path":"D:/a","icon":"#010203"}]}"##).unwrap();
        assert_eq!(watch.reload(&file).unwrap().unwrap().color(path).unwrap().icon, 0x010203);
        fs::remove_file(&file).unwrap();
        assert!(watch.reload(&file).unwrap().unwrap().0.is_empty());
        assert!(watch.reload(&file).unwrap().is_none());
    }

    #[test]
    fn bom_invalid_rows_and_last_valid_rule() {
        let json = r##"{"rules":[null,{"path":"D:/Ä","icon":"#111111"},
            {"path":"d:\\ä\\","icon":"#f97316"},{"path":"D:/Ä","icon":"#+12345"},
            {"path":"D:/bad","icon":"#123"},{"path":"D:/bad","icon":42},
            {"path":"D:relative","icon":"#123456"},{"path":"relative","icon":"#123456"}]}"##;
        let rules = Rules::parse(&format!("\u{feff}{json}"));
        assert_eq!(rules.0.len(), 1);
        assert_eq!(rules.color(Path::new("D:/Ä")).unwrap().icon, 0xf97316);
        for invalid in ["{", "null", r#"{"rules":{}}"#] {
            assert!(Rules::parse(invalid).0.is_empty());
        }
    }

    #[test]
    fn directory_only_exact_item_in_listing_and_search() {
        let rules = Rules::parse(r##"{"rules":[{"path":"D:/a/b","icon":"#00ABcd"}]}"##);
        let hit = |root: &str, name: &str, kind| {
            rules.item(Path::new(root), &Entry::new(name, kind, 0, None, 0))
        };
        let dir = EntryKind::Dir;
        let expected = Some(Colors {
            icon: 0xabcd,
            background: None,
        });
        assert_eq!(hit("D:/a", "b", dir), expected);
        assert_eq!(hit("D:/", r"a\B", dir), expected);
        assert_eq!(hit("", r"d:\a\b", dir), expected);
        assert_eq!(hit("D:/a", "b", EntryKind::File), None);
        assert_eq!(hit("D:/a/b", "child", dir), None);
        assert_eq!(hit("D:/a", "bb", dir), None);
        assert_eq!(hit("D:/other", "b", dir), None);
    }

    #[test]
    fn background_is_alpha_last_and_exact() {
        let rules = Rules::parse(r##"{"rules":[
            {"path":"D:/a/b","icon":"#123456","background":"#3b82F626"},
            {"path":"D:/a/b","icon":"#123456ff","background":"#ffffffff"}
        ]}"##);
        let dir = Entry::new(r"a\B", EntryKind::Dir, 0, None, 0);
        let colors = rules.item(Path::new("D:/"), &dir).unwrap();
        assert_eq!(colors.icon, 0x123456);
        assert_eq!(colors.background, Some(0x3b82_f626));
        assert_eq!(rules.color(Path::new("D:/a/b/child")), None);
        assert_eq!(rules.color(Path::new("D:/a/bb")), None);
    }

    #[test]
    fn invalid_background_replaces_previous_rule_with_icon_only() {
        for invalid in ["#123456", "12345678", "#+1234567", "#1234567g", "#123456789"] {
            let rules = Rules::parse(&serde_json::json!({"rules": [
                {"path":"D:/a","icon":"#111111","background":"#11223344"},
                {"path":"d:/A/","icon":"#222222","background":invalid}
            ]}).to_string());
            let colors = rules.color(Path::new("D:/a")).unwrap();
            assert_eq!(colors.icon, 0x222222);
            assert_eq!(colors.background, None);
        }
    }

    #[test]
    fn unc_and_drive_roots_require_absolute_paths() {
        assert_eq!(key(r"\\Host\Share\"), Some(r"\\host\share".to_owned()));
        assert_eq!(key("D:/"), key(r"d:\"));
        for invalid in ["D:", "/folder", "//host", "//host/", "D:/../folder"] {
            assert_eq!(key(invalid), None);
        }
    }
}
