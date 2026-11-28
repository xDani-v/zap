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

// ---------------------------------------------------------------------------
// Proyectos de VS Code
// ---------------------------------------------------------------------------

/// Busca Code.exe (o usa la ruta indicada en la configuración).
pub fn find_vscode(cfg: Option<&str>) -> Option<String> {
    let mut c: Vec<PathBuf> = Vec::new();
    if let Some(p) = cfg {
        c.push(PathBuf::from(p));
    }
    if let Ok(p) = std::env::var("LOCALAPPDATA") {
        c.push(PathBuf::from(p).join(r"Programs\Microsoft VS Code\Code.exe"));
    }
    if let Ok(p) = std::env::var("ProgramFiles") {
        c.push(PathBuf::from(p).join(r"Microsoft VS Code\Code.exe"));
    }
    if let Ok(p) = std::env::var("ProgramFiles(x86)") {
        c.push(PathBuf::from(p).join(r"Microsoft VS Code\Code.exe"));
    }
    c.into_iter().find(|p| p.is_file()).map(|p| p.to_string_lossy().into_owned())
}

/// Carpetas típicas donde la gente guarda sus proyectos (solo las que existen).
pub fn default_roots() -> Vec<String> {
    let Ok(up) = std::env::var("USERPROFILE") else { return Vec::new() };
    let up = PathBuf::from(up);
    [
        r"source\repos",
        r"Documents\GitHub",
        r"Documents\Projects",
        r"Documents\Proyectos",
        "Projects",
        "Proyectos",
        "dev",
        "repos",
        "code",
        "workspace",
    ]
    .iter()
    .map(|r| up.join(r))
    .filter(|p| p.is_dir())
    .map(|p| p.to_string_lossy().into_owned())
    .collect()
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hex = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok());
            if let Some(v) = hex {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn uri_to_path(u: &str) -> Option<String> {
    let r = u.strip_prefix("file:///")?;
    let mut p = percent_decode(r).replace('/', "\\");
    // Letra de unidad en mayúscula
    if p.len() > 1 && p.as_bytes()[1] == b':' {
        let first = p[..1].to_uppercase();
        p.replace_range(..1, &first);
    }
    Some(p)
}

fn find_all(hay: &[u8], needle: &[u8]) -> Vec<usize> {
    let mut v = Vec::new();
    if needle.is_empty() || hay.len() < needle.len() {
        return v;
    }
    let mut i = 0;
    while i + needle.len() <= hay.len() {
        if &hay[i..i + needle.len()] == needle {
            v.push(i);
            i += needle.len();
        } else {
            i += 1;
        }
    }
    v
}

/// Extrae el objeto JSON que empieza poco después de `start`.
fn json_block(data: &[u8], start: usize) -> Option<String> {
    let lim = (start + 200).min(data.len());
    let mut i = start;
    while i < lim && data[i] != b'{' {
        i += 1;
    }
    if i >= lim {
        return None;
    }
    let begin = i;
    let (mut depth, mut in_str, mut esc) = (0i32, false, false);
    while i < data.len() && i - begin < 400_000 {
        let b = data[i];
        if in_str {
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                in_str = false;
            }
        } else {
            match b {
                b'"' => in_str = true,
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(String::from_utf8_lossy(&data[begin..=i]).into_owned());
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    None
}

fn uris_in(block: &str) -> Vec<String> {
    let mut found: Vec<(usize, String)> = Vec::new();
    for key in ["\"folderUri\":\"", "\"configPath\":\""] {
        let mut from = 0;
        while let Some(i) = block[from..].find(key) {
            let s = from + i + key.len();
            if let Some(e) = block[s..].find('"') {
                found.push((s, block[s..s + e].to_string()));
                from = s + e;
            } else {
                break;
            }
        }
    }
    found.sort_by_key(|f| f.0);
    found.into_iter().map(|f| f.1).collect()
}

/// Proyectos abiertos recientemente en VS Code (lee su base de datos de estado, solo lectura).
pub fn vscode_recents() -> Vec<String> {
    let Ok(appdata) = std::env::var("APPDATA") else { return Vec::new() };
    let dir = PathBuf::from(appdata).join(r"Code\User\globalStorage");
    let key = b"history.recentlyOpenedPathsList";
    let mut uris: Vec<String> = Vec::new();
    for f in ["state.vscdb-wal", "state.vscdb"] {
        let p = dir.join(f);
        let Ok(meta) = fs::metadata(&p) else { continue };
        if meta.len() > 256 * 1024 * 1024 {
            continue;
        }
        let Ok(data) = fs::read(&p) else { continue };
        for pos in find_all(&data, key).into_iter().rev() {
            if let Some(b) = json_block(&data, pos + key.len()) {
                uris.extend(uris_in(&b));
            }
        }
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for u in uris {
        if let Some(p) = uri_to_path(&u) {
            if seen.insert(p.to_lowercase()) && Path::new(&p).exists() {
                out.push(p);
            }
        }
    }
    out
}

fn push_project(out: &mut Vec<Entry>, seen: &mut HashSet<String>, path: String) {
    if !seen.insert(path.to_lowercase()) {
        return;
    }
    let p = Path::new(&path);
    let is_ws = path.to_lowercase().ends_with(".code-workspace");
    let name = if is_ws {
        format!("{} (workspace)", p.file_stem().and_then(|s| s.to_str()).unwrap_or("workspace"))
    } else {
        p.file_name().and_then(|s| s.to_str()).unwrap_or(&path).to_string()
    };
    out.push(Entry { name, target: path, uwp: false });
}

/// Recientes de VS Code (primero) + subcarpetas de las carpetas de proyectos configuradas.
pub fn scan_projects(roots: &[String]) -> Vec<Entry> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for p in vscode_recents() {
        push_project(&mut out, &mut seen, p);
    }
    for r in roots {
        let Ok(rd) = fs::read_dir(r) else { continue };
        let mut dirs: Vec<PathBuf> = rd
            .flatten()
            .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
            .map(|e| e.path())
            .filter(|p| {
                let n = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
                !n.starts_with('.') && n != "node_modules" && n != "$RECYCLE.BIN"
            })
            .collect();
        dirs.sort_by_key(|p| p.to_string_lossy().to_lowercase());
        for d in dirs {
            push_project(&mut out, &mut seen, d.to_string_lossy().into_owned());
        }
    }
    out
}