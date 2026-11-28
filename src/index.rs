//! Indexado de aplicaciones: accesos directos del menú Inicio / escritorio + apps de la Tienda.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use windows::core::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::*;

#[derive(Clone)]
pub struct Entry {
    pub name: String,
    /// Ruta del archivo (File) o AppID (Uwp)
    pub target: String,
    pub uwp: bool,
}

fn skip_name(n: &str) -> bool {
    let l = n.to_lowercase();
    l.contains("uninstall") || l.contains("desinstal")
}

fn walk(dir: &Path, depth: u32, out: &mut Vec<Entry>) {
    if depth > 6 {
        return;
    }
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            walk(&p, depth + 1, out);
            continue;
        }
        let ext = p
            .extension()
            .and_then(|x| x.to_str())
            .map(|x| x.to_lowercase())
            .unwrap_or_default();
        if !matches!(ext.as_str(), "lnk" | "exe" | "url" | "appref-ms") {
            continue;
        }
        let Some(name) = p.file_stem().and_then(|s| s.to_str()) else { continue };
        if skip_name(name) {
            continue;
        }
        out.push(Entry {
            name: name.to_string(),
            target: p.to_string_lossy().into_owned(),
            uwp: false,
        });
    }
}

pub fn scan_files() -> Vec<Entry> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let rel = r"Microsoft\Windows\Start Menu\Programs";
    if let Ok(p) = std::env::var("ProgramData") {
        dirs.push(PathBuf::from(p).join(rel));
    }
    if let Ok(p) = std::env::var("APPDATA") {
        dirs.push(PathBuf::from(p).join(rel));
    }
    if let Ok(p) = std::env::var("USERPROFILE") {
        dirs.push(PathBuf::from(p).join("Desktop"));
    }
    if let Ok(p) = std::env::var("PUBLIC") {
        dirs.push(PathBuf::from(p).join("Desktop"));
    }
    let mut all = Vec::new();
    for d in dirs {
        walk(&d, 0, &mut all);
    }
    let mut seen = HashSet::new();
    all.retain(|e| seen.insert(e.name.to_lowercase()));
    all
}

pub fn data_dir() -> PathBuf {
    let base = std::env::var("APPDATA").unwrap_or_else(|_| ".".into());
    let d = PathBuf::from(base).join("zap");
    let _ = fs::create_dir_all(&d);
    d
}

fn parse_uwp(text: &str) -> Vec<Entry> {
    let mut v = Vec::new();
    for line in text.lines() {
        let line = line.trim_matches(|c: char| c == '\u{feff}' || c.is_whitespace());
        if let Some((n, id)) = line.split_once('|') {
            let (n, id) = (n.trim(), id.trim());
            if !n.is_empty() && !id.is_empty() && !skip_name(n) {
                v.push(Entry { name: n.to_string(), target: id.to_string(), uwp: true });
            }
        }
    }
    v
}

pub fn load_uwp_cache() -> Vec<Entry> {
    fs::read_to_string(data_dir().join("apps.cache"))
        .map(|t| parse_uwp(&t))
        .unwrap_or_default()
}

/// Apps de la Tienda y del sistema: enumera la carpeta virtual shell:AppsFolder (API nativa, sin PowerShell).
pub fn scan_uwp() -> Vec<Entry> {
    let mut text = String::new();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let folder: Result<IShellItem> = SHCreateItemFromParsingName(w!("shell:AppsFolder"), None);
        if let Ok(folder) = folder {
            let en: Result<IEnumShellItems> = folder.BindToHandler(None, &BHID_EnumItems);
            if let Ok(en) = en {
                loop {
                    let mut arr: [Option<IShellItem>; 1] = [None];
                    let mut fetched = 0u32;
                    if en.Next(&mut arr, Some(&mut fetched)).is_err() || fetched == 0 {
                        break;
                    }
                    let Some(it) = arr[0].take() else { break };
                    let name = it.GetDisplayName(SIGDN_NORMALDISPLAY);
                    let id = it.GetDisplayName(SIGDN_PARENTRELATIVEPARSING);
                    if let (Ok(n), Ok(i)) = (name, id) {
                        if let (Ok(n2), Ok(i2)) = (n.to_string(), i.to_string()) {
                            text.push_str(&format!("{}|{}\n", n2, i2));
                        }
                        CoTaskMemFree(Some(n.0 as *const _));
                        CoTaskMemFree(Some(i.0 as *const _));
                    }
                }
            }
        }
        CoUninitialize();
    }
    let v = parse_uwp(&text);
    if !v.is_empty() {
        let _ = fs::write(data_dir().join("apps.cache"), text);
    }
    v
}