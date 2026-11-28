#![windows_subsystem = "windows"]

mod calc;
mod index;

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::thread;
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const WM_INDEX: u32 = WM_APP + 1;
const WM_TRAY: u32 = WM_APP + 2;
const HOTKEY_ID: i32 = 1;

// Colores (0x00BBGGRR)
const fn rgb(r: u32, g: u32, b: u32) -> u32 {
    r | (g << 8) | (b << 16)
}
const C_BG: u32 = rgb(30, 31, 36);
const C_SEL: u32 = rgb(52, 56, 70);
const C_TEXT: u32 = rgb(236, 237, 241);
const C_SUB: u32 = rgb(140, 145, 160);
const C_HINT: u32 = rgb(115, 119, 132);
const C_SEP: u32 = rgb(54, 56, 64);
const C_ACCENT: u32 = rgb(99, 140, 255);
const C_ICONBG: u32 = rgb(68, 74, 96);

#[derive(Clone, Copy, PartialEq)]
enum Sys {
    Quit,
    Reload,
    Lock,
    Sleep,
    Shutdown,
    Restart,
    Logoff,
}

#[derive(Clone)]
enum Action {
    None,
    Open(String),
    Uwp(String),
    Url(String),
    Copy(String),
    Cmd(String),
    Sys(Sys),
    Project(String),
}

#[derive(Clone)]
enum Icon {
    Path(String),
    Letter(char),
}

#[derive(Clone)]
struct Row {
    title: String,
    sub: String,
    action: Action,
    icon: Icon,
    hist: Option<String>,
}

struct Cand {
    name: String,
    key: String,
    sub: String,
    action: Action,
    icon: Icon,
    is_project: bool,
}

struct Web {
    kw: String,
    label: String,
    url: String,
}

struct App {
    hwnd: isize,
    dpi: i32,
    query: String,
    rows: Vec<Row>,
    sel: usize,
    files: Vec<index::Entry>,
    uwp: Vec<index::Entry>,
    cands: Vec<Cand>,
    history: HashMap<String, u32>,
    icons: HashMap<String, isize>,
    matcher: Matcher,
    f_input: HFONT,
    f_title: HFONT,
    f_sub: HFONT,
    pending_high: Option<u16>,
    hotkey: (HOT_KEY_MODIFIERS, u32),
    max_rows: usize,
    webs: Vec<Web>,
    wm_taskbar: u32,
    projects: Vec<index::Entry>,
    project_roots: Vec<String>,
    code_exe: Option<String>,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn hw(x: isize) -> HWND {
    HWND(x as *mut c_void)
}

fn encode_url(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => o.push(b as char),
            b' ' => o.push('+'),
            _ => o.push_str(&format!("%{:02X}", b)),
        }
    }
    o
}

const DEFAULT_CONFIG: &str = "# Zap - configuración (reinicia Zap después de editar)\r\n\
# Atajo global. Ejemplos: Alt+Space, Ctrl+Space, Win+Space, Ctrl+Alt+K\r\n\
hotkey=Alt+Space\r\n\
# Máximo de resultados visibles (1-10)\r\n\
max_results=8\r\n\
# Búsquedas web: web=palabra|Nombre|URL (usa {} donde va el texto)\r\n\
web=g|Google|https://www.google.com/search?q={}\r\n\
web=yt|YouTube|https://www.youtube.com/results?search_query={}\r\n\
web=ddg|DuckDuckGo|https://duckduckgo.com/?q={}\r\n\
web=w|Wikipedia|https://es.wikipedia.org/w/index.php?search={}\r\n\
web=maps|Google Maps|https://www.google.com/maps/search/{}\r\n\
web=gh|GitHub|https://github.com/search?q={}\r\n\
# Proyectos de VS Code: carpetas cuyas subcarpetas son tus proyectos (una línea por carpeta).\r\n\
# Si no pones ninguna, Zap prueba carpetas típicas (dev, Projects, source\\repos, ...).\r\n\
# projects=C:\\Users\\TuUsuario\\dev\r\n\
# Ruta de Code.exe (opcional, normalmente se detecta sola)\r\n\
# vscode=C:\\Users\\TuUsuario\\AppData\\Local\\Programs\\Microsoft VS Code\\Code.exe\r\n";

fn parse_hotkey(s: &str) -> Option<(HOT_KEY_MODIFIERS, u32)> {
    let mut mods = MOD_NOREPEAT;
    let mut vk = 0u32;
    for part in s.split('+') {
        let p = part.trim().to_lowercase();
        match p.as_str() {
            "alt" => mods |= MOD_ALT,
            "ctrl" | "control" => mods |= MOD_CONTROL,
            "shift" => mods |= MOD_SHIFT,
            "win" | "windows" => mods |= MOD_WIN,
            "space" | "espacio" => vk = 0x20,
            k if k.len() == 1 => {
                let c = k.chars().next()?.to_ascii_uppercase();
                if c.is_ascii_alphanumeric() {
                    vk = c as u32;
                } else {
                    return None;
                }
            }
            k if k.starts_with('f') => {
                let n: u32 = k[1..].parse().ok()?;
                if (1..=12).contains(&n) {
                    vk = 0x70 + n - 1;
                } else {
                    return None;
                }
            }
            _ => return None,
        }
    }
    if vk == 0 {
        None
    } else {
        Some((mods, vk))
    }
}

impl App {
    unsafe fn new() -> App {
        let dpi = GetDpiForSystem().max(96) as i32;
        let mk = |px: i32, weight: i32| -> HFONT {
            CreateFontW(
                -(px * dpi / 96),
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0,
                w!("Segoe UI"),
            )
        };

        // Config
        let dir = index::data_dir();
        let cfg_path = dir.join("config.txt");
        if !cfg_path.exists() {
            let _ = std::fs::write(&cfg_path, DEFAULT_CONFIG);
        }
        let cfg = std::fs::read_to_string(&cfg_path).unwrap_or_else(|_| DEFAULT_CONFIG.to_string());
        let mut hotkey = parse_hotkey("Alt+Space").unwrap();
        let mut max_rows = 8usize;
        let mut webs: Vec<Web> = Vec::new();
        let mut project_roots: Vec<String> = Vec::new();
        let mut vscode_cfg: Option<String> = None;
        for line in cfg.lines() {
            let line = line.trim();
            if line.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                match k.trim() {
                    "hotkey" => {
                        if let Some(h) = parse_hotkey(v) {
                            hotkey = h;
                        }
                    }
                    "max_results" => {
                        if let Ok(n) = v.trim().parse::<usize>() {
                            max_rows = n.clamp(1, 10);
                        }
                    }
                    "projects" => {
                        let up = std::env::var("USERPROFILE").unwrap_or_default();
                        let p = v.trim().replace("%USERPROFILE%", &up);
                        if !p.is_empty() {
                            project_roots.push(p);
                        }
                    }
                    "vscode" => {
                        let p = v.trim().to_string();
                        if !p.is_empty() {
                            vscode_cfg = Some(p);
                        }
                    }
                    "web" => {
                        let p: Vec<&str> = v.splitn(3, '|').collect();
                        if p.len() == 3 {
                            webs.push(Web {
                                kw: p[0].trim().to_lowercase(),
                                label: p[1].trim().to_string(),
                                url: p[2].trim().to_string(),
                            });
                        }
                    }
                    _ => {}
                }
            }
        }

        // Historial de uso
        let mut history = HashMap::new();
        if let Ok(t) = std::fs::read_to_string(dir.join("history.txt")) {
            for l in t.lines() {
                if let Some((c, n)) = l.split_once('\t') {
                    if let Ok(c) = c.parse::<u32>() {
                        history.insert(n.to_string(), c);
                    }
                }
            }
        }

        if project_roots.is_empty() {
            project_roots = index::default_roots();
        }
        let code_exe = index::find_vscode(vscode_cfg.as_deref());

        let mut cfgm = Config::DEFAULT;
        cfgm.prefer_prefix = true;

        let mut app = App {
            hwnd: 0,
            dpi,
            query: String::new(),
            rows: Vec::new(),
            sel: 0,
            files: Vec::new(),
            uwp: index::load_uwp_cache(),
            cands: Vec::new(),
            history,
            icons: HashMap::new(),
            matcher: Matcher::new(cfgm),
            f_input: mk(22, 400),
            f_title: mk(16, 400),
            f_sub: mk(12, 400),
            pending_high: None,
            hotkey,
            max_rows,
            webs,
            wm_taskbar: RegisterWindowMessageW(w!("TaskbarCreated")),
            projects: Vec::new(),
            project_roots,
            code_exe,
        };
        app.rebuild();
        app
    }

    fn s(&self, v: i32) -> i32 {
        v * self.dpi / 96
    }
    fn width(&self) -> i32 {
        self.s(640)
    }
    fn input_h(&self) -> i32 {
        self.s(64)
    }
    fn row_h(&self) -> i32 {
        self.s(56)
    }
    fn height(&self) -> i32 {
        let n = self.rows.len() as i32;
        if n == 0 {
            self.input_h()
        } else {
            self.input_h() + self.s(6) + n * self.row_h() + self.s(8)
        }
    }

    fn rebuild(&mut self) {
        let mut c: Vec<Cand> = Vec::new();
        let mut names = std::collections::HashSet::new();
        for e in &self.files {
            names.insert(e.name.to_lowercase());
            c.push(Cand {
                name: e.name.clone(),
                key: e.name.to_lowercase(),
                sub: "Aplicación".into(),
                action: Action::Open(e.target.clone()),
                icon: Icon::Path(e.target.clone()),
                is_project: false,
            });
        }
        for e in &self.uwp {
            if names.insert(e.name.to_lowercase()) {
                c.push(Cand {
                    name: e.name.clone(),
                    key: e.name.to_lowercase(),
                    sub: "Aplicación".into(),
                    action: Action::Uwp(e.target.clone()),
                    icon: Icon::Letter(e.name.chars().next().unwrap_or('?').to_ascii_uppercase()),
                    is_project: false,
                });
            }
        }
        let sys: [(&str, Sys, char); 7] = [
            ("Bloquear pantalla (lock)", Sys::Lock, 'L'),
            ("Suspender (sleep)", Sys::Sleep, 'S'),
            ("Apagar (shutdown)", Sys::Shutdown, 'A'),
            ("Reiniciar (restart)", Sys::Restart, 'R'),
            ("Cerrar sesión (logoff)", Sys::Logoff, 'C'),
            ("Recargar índice de Zap (reload)", Sys::Reload, '↻'),
            ("Salir de Zap (exit quit)", Sys::Quit, '×'),
        ];
        for (n, s, ch) in sys {
            c.push(Cand {
                name: n.to_string(),
                key: n.to_lowercase(),
                sub: "Sistema".into(),
                action: Action::Sys(s),
                icon: Icon::Letter(ch),
                is_project: false,
            });
        }
        for e in &self.projects {
            let icon = match &self.code_exe {
                Some(x) => Icon::Path(x.clone()),
                None => Icon::Path(e.target.clone()),
            };
            c.push(Cand {
                name: e.name.clone(),
                key: format!("proj|{}", e.target.to_lowercase()),
                sub: format!("Proyecto · {}", e.target),
                action: Action::Project(e.target.clone()),
                icon,
                is_project: true,
            });
        }
        self.cands = c;
    }

    fn refresh(&mut self) {
        self.sel = 0;
        let q = self.query.trim().to_string();
        let mut rows: Vec<Row> = Vec::new();
        let max = self.max_rows;

        // Modo proyectos: "code ", "c " o "p " + texto
        {
            let raw = self.query.to_lowercase();
            let mut pm: Option<String> = None;
            for pfx in ["code ", "c ", "p "] {
                if raw.starts_with(pfx) {
                    pm = Some(self.query.get(pfx.len()..).unwrap_or("").trim().to_string());
                    break;
                }
            }
            if let Some(rest) = pm {
                let mut items: Vec<(u32, usize)> = Vec::new();
                if rest.is_empty() {
                    for (i, c) in self.cands.iter().enumerate() {
                        if c.is_project {
                            items.push((self.history.get(&c.key).copied().unwrap_or(0), i));
                        }
                    }
                } else {
                    let pat = Pattern::parse(&rest, CaseMatching::Smart, Normalization::Smart);
                    let mut buf: Vec<char> = Vec::new();
                    for (i, c) in self.cands.iter().enumerate() {
                        if !c.is_project {
                            continue;
                        }
                        if let Some(s) = pat.score(Utf32Str::new(&c.name, &mut buf), &mut self.matcher) {
                            let boost = self.history.get(&c.key).copied().unwrap_or(0).min(20) * 5;
                            items.push((s + boost, i));
                        }
                    }
                }
                items.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
                for (_, i) in items.into_iter().take(max) {
                    let c = &self.cands[i];
                    rows.push(Row {
                        title: c.name.clone(),
                        sub: c.sub.clone(),
                        action: c.action.clone(),
                        icon: c.icon.clone(),
                        hist: Some(c.key.clone()),
                    });
                }
                if rows.is_empty() {
                    rows.push(Row {
                        title: "No hay proyectos que mostrar".into(),
                        sub: "Añade carpetas con projects=C:\\ruta en la configuración (icono de bandeja)".into(),
                        action: Action::None,
                        icon: Icon::Letter('!'),
                        hist: None,
                    });
                }
                self.rows = rows;
                return;
            }
        }

        if q.is_empty() {
            // Más usadas
            let mut used: Vec<(&Cand, u32)> = self
                .cands
                .iter()
                .filter_map(|c| self.history.get(&c.key).map(|n| (c, *n)))
                .filter(|(c, _)| !matches!(c.action, Action::Sys(_)))
                .collect();
            used.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.name.cmp(&b.0.name)));
            for (c, _) in used.into_iter().take(max) {
                rows.push(Row {
                    title: c.name.clone(),
                    sub: "Más usadas".into(),
                    action: c.action.clone(),
                    icon: c.icon.clone(),
                    hist: Some(c.key.clone()),
                });
            }
            self.rows = rows;
            return;
        }

        // Comando directo
        if let Some(cmd) = q.strip_prefix('>') {
            let cmd = cmd.trim();
            if !cmd.is_empty() {
                rows.push(Row {
                    title: format!("Ejecutar: {}", cmd),
                    sub: "Abre una consola con este comando".into(),
                    action: Action::Cmd(cmd.to_string()),
                    icon: Icon::Letter('>'),
                    hist: None,
                });
            }
            self.rows = rows;
            return;
        }

        // Calculadora
        if let Some(r) = calc::try_calc(&q) {
            rows.push(Row {
                title: format!("= {}", r),
                sub: "Pulsa Enter para copiar el resultado".into(),
                action: Action::Copy(r),
                icon: Icon::Letter('='),
                hist: None,
            });
        }

        // URL directa
        let ql = q.to_lowercase();
        if ql.starts_with("http://") || ql.starts_with("https://") || ql.starts_with("www.") {
            let url = if ql.starts_with("www.") { format!("https://{}", q) } else { q.clone() };
            rows.push(Row {
                title: format!("Abrir {}", q),
                sub: "Abrir en el navegador".into(),
                action: Action::Url(url),
                icon: Icon::Letter('↗'),
                hist: None,
            });
        }

        // Búsqueda web con palabra clave
        if let Some((kw, rest)) = q.split_once(' ') {
            let rest = rest.trim();
            if !rest.is_empty() {
                if let Some(w) = self.webs.iter().rev().find(|w| w.kw == kw.to_lowercase()) {
                    rows.push(Row {
                        title: format!("{}: {}", w.label, rest),
                        sub: "Pulsa Enter para buscar en la web".into(),
                        action: Action::Url(w.url.replace("{}", &encode_url(rest))),
                        icon: Icon::Letter('↗'),
                        hist: None,
                    });
                }
            }
        }

        // Búsqueda difusa de apps y comandos
        let pat = Pattern::parse(&q, CaseMatching::Smart, Normalization::Smart);
        let mut buf: Vec<char> = Vec::new();
        let mut scored: Vec<(u32, usize)> = Vec::new();
        for (i, c) in self.cands.iter().enumerate() {
            if let Some(s) = pat.score(Utf32Str::new(&c.name, &mut buf), &mut self.matcher) {
                let boost = self.history.get(&c.key).copied().unwrap_or(0).min(20) * 5;
                scored.push((s + boost, i));
            }
        }
        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then(self.cands[a.1].name.len().cmp(&self.cands[b.1].name.len()))
        });
        for (_, i) in scored {
            if rows.len() >= max {
                break;
            }
            let c = &self.cands[i];
            rows.push(Row {
                title: c.name.clone(),
                sub: c.sub.clone(),
                action: c.action.clone(),
                icon: c.icon.clone(),
                hist: Some(c.key.clone()),
            });
        }
        rows.truncate(max);

        // Sin resultados: ofrecer buscar en la web
        if rows.is_empty() {
            if let Some(w) = self.webs.first() {
                rows.push(Row {
                    title: format!("Buscar en {}: {}", w.label, q),
                    sub: "Sin resultados locales".into(),
                    action: Action::Url(w.url.replace("{}", &encode_url(&q))),
                    icon: Icon::Letter('↗'),
                    hist: None,
                });
            }
        }
        self.rows = rows;
    }

    fn bump(&mut self, key: &str) {
        *self.history.entry(key.to_string()).or_insert(0) += 1;
        let mut s = String::new();
        for (n, c) in &self.history {
            s.push_str(&format!("{}\t{}\n", c, n));
        }
        let _ = std::fs::write(index::data_dir().join("history.txt"), s);
    }

    unsafe fn icon_for(&mut self, path: &str) -> Option<HICON> {
        if let Some(&h) = self.icons.get(path) {
            return if h == 0 { None } else { Some(HICON(h as *mut c_void)) };
        }
        let mut sfi = SHFILEINFOW::default();
        let wp = wide(path);
        let r = SHGetFileInfoW(
            PCWSTR(wp.as_ptr()),
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut sfi),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        );
        let h = if r != 0 { sfi.hIcon.0 as isize } else { 0 };
        self.icons.insert(path.to_string(), h);
        if h == 0 {
            None
        } else {
            Some(HICON(h as *mut c_void))
        }
    }
}

// ---------- Dibujo ----------

unsafe fn fill(hdc: HDC, rc: &RECT, c: u32) {
    let b = CreateSolidBrush(COLORREF(c));
    FillRect(hdc, rc, b);
    let _ = DeleteObject(b.into());
}

unsafe fn round_fill(hdc: HDC, rc: &RECT, c: u32, r: i32) {
    let b = CreateSolidBrush(COLORREF(c));
    let ob = SelectObject(hdc, b.into());
    let op = SelectObject(hdc, GetStockObject(NULL_PEN));
    let _ = RoundRect(hdc, rc.left, rc.top, rc.right, rc.bottom, r, r);
    SelectObject(hdc, op);
    SelectObject(hdc, ob);
    let _ = DeleteObject(b.into());
}

unsafe fn draw_text(hdc: HDC, s: &str, mut rc: RECT, flags: DRAW_TEXT_FORMAT) {
    let mut w: Vec<u16> = s.encode_utf16().collect();
    if w.is_empty() {
        return;
    }
    DrawTextW(hdc, &mut w, &mut rc, flags);
}

unsafe fn text_width(hdc: HDC, s: &str) -> i32 {
    let w: Vec<u16> = s.encode_utf16().collect();
    let mut sz = SIZE::default();
    let _ = GetTextExtentPoint32W(hdc, &w, &mut sz);
    sz.cx
}

unsafe fn paint(app: &mut App, hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let hdc = BeginPaint(hwnd, &mut ps);
    let mut rc = RECT::default();
    let _ = GetClientRect(hwnd, &mut rc);
    let (w, h) = (rc.right, rc.bottom);
    let mem = CreateCompatibleDC(Some(hdc));
    let bmp = CreateCompatibleBitmap(hdc, w, h);
    let old = SelectObject(mem, bmp.into());

    fill(mem, &RECT { left: 0, top: 0, right: w, bottom: h }, C_BG);
    SetBkMode(mem, TRANSPARENT);

    let pad = app.s(20);
    let ih = app.input_h();
    let rh = app.row_h();
    let single = DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX | DT_LEFT;

    // Campo de texto
    SelectObject(mem, app.f_input.into());
    let irc = RECT { left: pad, top: 0, right: w - pad, bottom: ih };
    let mut cx = pad;
    if app.query.is_empty() {
        SetTextColor(mem, COLORREF(C_HINT));
        draw_text(mem, "Escribe para buscar…", irc, single);
    } else {
        SetTextColor(mem, COLORREF(C_TEXT));
        draw_text(mem, &app.query, irc, single);
        cx = pad + text_width(mem, &app.query).min(w - 2 * pad);
    }
    let ch = app.s(28);
    fill(
        mem,
        &RECT { left: cx + 1, top: (ih - ch) / 2, right: cx + 3, bottom: (ih - ch) / 2 + ch },
        C_ACCENT,
    );

    let rows = app.rows.clone();
    if !rows.is_empty() {
        fill(mem, &RECT { left: pad, top: ih, right: w - pad, bottom: ih + 1 }, C_SEP);
    }
    let isz = app.s(32);
    for (i, row) in rows.iter().enumerate() {
        let top = ih + app.s(6) + i as i32 * rh;
        let r = RECT { left: app.s(8), top, right: w - app.s(8), bottom: top + rh };
        if i == app.sel {
            round_fill(mem, &r, C_SEL, app.s(10));
        }
        let ix = app.s(20);
        let iy = top + (rh - isz) / 2;
        let mut drawn = false;
        if let Icon::Path(p) = &row.icon {
            if let Some(hi) = app.icon_for(p) {
                let _ = DrawIconEx(mem, ix, iy, hi, isz, isz, 0, None, DI_NORMAL);
                drawn = true;
            }
        }
        if !drawn {
            let ch = match &row.icon {
                Icon::Letter(c) => *c,
                Icon::Path(_) => row.title.chars().next().unwrap_or('?').to_ascii_uppercase(),
            };
            let br = RECT { left: ix, top: iy, right: ix + isz, bottom: iy + isz };
            round_fill(mem, &br, C_ICONBG, app.s(10));
            SelectObject(mem, app.f_title.into());
            SetTextColor(mem, COLORREF(C_TEXT));
            draw_text(mem, &ch.to_string(), br, DT_SINGLELINE | DT_VCENTER | DT_CENTER | DT_NOPREFIX);
        }
        let tx = app.s(68);
        SelectObject(mem, app.f_title.into());
        SetTextColor(mem, COLORREF(C_TEXT));
        draw_text(
            mem,
            &row.title,
            RECT { left: tx, top: top + app.s(7), right: w - app.s(20), bottom: top + app.s(31) },
            single,
        );
        SelectObject(mem, app.f_sub.into());
        SetTextColor(mem, COLORREF(C_SUB));
        draw_text(
            mem,
            &row.sub,
            RECT { left: tx, top: top + app.s(31), right: w - app.s(20), bottom: top + app.s(50) },
            single,
        );
    }

    let _ = BitBlt(hdc, 0, 0, w, h, Some(mem), 0, 0, SRCCOPY);
    SelectObject(mem, old);
    let _ = DeleteObject(bmp.into());
    let _ = DeleteDC(mem);
    let _ = EndPaint(hwnd, &ps);
}

// ---------- Acciones de ventana ----------

unsafe fn relayout(hwnd: HWND) {
    if let Some((w, h)) = with_app(|a| (a.width(), a.height())) {
        let _ = SetWindowPos(hwnd, None, 0, 0, w, h, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

unsafe fn force_foreground(hwnd: HWND) {
    let fg = GetForegroundWindow();
    let cur = GetCurrentThreadId();
    let fg_tid = if fg.0.is_null() { 0 } else { GetWindowThreadProcessId(fg, None) };
    if fg_tid != 0 && fg_tid != cur {
        let _ = AttachThreadInput(cur, fg_tid, true);
        let _ = SetForegroundWindow(hwnd);
        let _ = AttachThreadInput(cur, fg_tid, false);
    } else {
        let _ = SetForegroundWindow(hwnd);
    }
    let _ = SetFocus(Some(hwnd));
}

unsafe fn show(hwnd: HWND) {
    with_app(|a| {
        a.query.clear();
        a.pending_high = None;
        a.refresh();
    });
    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
    let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let _ = GetMonitorInfoW(mon, &mut mi);
    let work = mi.rcWork;
    let (w, h) = with_app(|a| (a.width(), a.height())).unwrap_or((640, 64));
    let x = work.left + (work.right - work.left - w) / 2;
    let y = work.top + (work.bottom - work.top) / 5;
    let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_SHOWWINDOW);
    force_foreground(hwnd);
    let _ = InvalidateRect(Some(hwnd), None, false);
}

unsafe fn hide(hwnd: HWND) {
    let _ = ShowWindow(hwnd, SW_HIDE);
}

unsafe fn toggle(hwnd: HWND) {
    if IsWindowVisible(hwnd).as_bool() {
        hide(hwnd);
    } else {
        show(hwnd);
    }
}

unsafe fn shell_open(file: &str, args: Option<&str>) {
    let f = wide(file);
    let a = args.map(wide);
    ShellExecuteW(
        None,
        w!("open"),
        PCWSTR(f.as_ptr()),
        match &a {
            Some(v) => PCWSTR(v.as_ptr()),
            None => PCWSTR::null(),
        },
        PCWSTR::null(),
        SW_SHOWNORMAL,
    );
}

fn spawn_hidden(prog: &str, args: &[&str]) {
    let _ = Command::new(prog).args(args).creation_flags(0x0800_0000).spawn();
}

unsafe fn clipboard_set(hwnd: HWND, text: &str) {
    if OpenClipboard(Some(hwnd)).is_err() {
        return;
    }
    let _ = EmptyClipboard();
    let w = wide(text);
    if let Ok(h) = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2) {
        let p = GlobalLock(h) as *mut u16;
        if !p.is_null() {
            std::ptr::copy_nonoverlapping(w.as_ptr(), p, w.len());
            let _ = GlobalUnlock(h);
            let _ = SetClipboardData(13, Some(HANDLE(h.0)));
        }
    }
    let _ = CloseClipboard();
}

unsafe fn clipboard_get(hwnd: HWND) -> Option<String> {
    OpenClipboard(Some(hwnd)).ok()?;
    let mut out = None;
    if let Ok(h) = GetClipboardData(13) {
        let g = HGLOBAL(h.0);
        let p = GlobalLock(g) as *const u16;
        if !p.is_null() {
            let mut n = 0;
            while *p.add(n) != 0 && n < 4096 {
                n += 1;
            }
            out = Some(String::from_utf16_lossy(std::slice::from_raw_parts(p, n)));
            let _ = GlobalUnlock(g);
        }
    }
    let _ = CloseClipboard();
    out
}

unsafe fn run_action(hwnd: HWND, a: Action) {
    match a {
        Action::None => {}
        Action::Open(p) => shell_open(&p, None),
        Action::Uwp(id) => shell_open("explorer.exe", Some(&format!("shell:AppsFolder\\{}", id))),
        Action::Url(u) => shell_open(&u, None),
        Action::Copy(t) => clipboard_set(hwnd, &t),
        Action::Cmd(c) => {
            let _ = Command::new("cmd.exe")
                .raw_arg(format!("/k {}", c))
                .creation_flags(0x0000_0010) // CREATE_NEW_CONSOLE
                .spawn();
        }
        Action::Project(p) => {
            let code = with_app(|a| a.code_exe.clone()).flatten();
            match code {
                Some(exe) => shell_open(&exe, Some(&format!("\"{}\"", p))),
                None => {
                    let _ = Command::new("cmd.exe")
                        .raw_arg(format!("/c code \"{}\"", p))
                        .creation_flags(0x0800_0000)
                        .spawn();
                }
            }
        }
        Action::Sys(s) => match s {
            Sys::Quit => {
                let _ = DestroyWindow(hwnd);
            }
            Sys::Reload => start_index(hwnd),
            Sys::Lock => spawn_hidden("rundll32.exe", &["user32.dll,LockWorkStation"]),
            Sys::Sleep => spawn_hidden("rundll32.exe", &["powrprof.dll,SetSuspendState", "0,1,0"]),
            Sys::Shutdown => spawn_hidden("shutdown.exe", &["/s", "/t", "0"]),
            Sys::Restart => spawn_hidden("shutdown.exe", &["/r", "/t", "0"]),
            Sys::Logoff => spawn_hidden("shutdown.exe", &["/l"]),
        },
    }
}

unsafe fn execute(hwnd: HWND, ctrl: bool) {
    let Some(Some(row)) = with_app(|a| a.rows.get(a.sel).cloned()) else { return };
    if matches!(row.action, Action::None) {
        return;
    }
    hide(hwnd);
    if let Some(h) = &row.hist {
        with_app(|a| a.bump(h));
    }
    // Ctrl+Enter en un proyecto: abrir la carpeta en el Explorador
    if ctrl {
        if let Action::Project(p) = &row.action {
            let folder = if p.to_lowercase().ends_with(".code-workspace") {
                std::path::Path::new(p).parent().map(|x| x.to_string_lossy().into_owned()).unwrap_or(p.clone())
            } else {
                p.clone()
            };
            shell_open(&folder, None);
            return;
        }
    }
    run_action(hwnd, row.action);
}

// ---------- Indexado en segundo plano ----------

fn post_index(h: isize, kind: usize, v: Vec<index::Entry>) {
    let b = Box::into_raw(Box::new(v));
    unsafe {
        let _ = PostMessageW(Some(hw(h)), WM_INDEX, WPARAM(kind), LPARAM(b as isize));
    }
}

fn start_index(hwnd: HWND) {
    let h = hwnd.0 as isize;
    let roots = with_app(|a| a.project_roots.clone()).unwrap_or_default();
    thread::spawn(move || {
        post_index(h, 0, index::scan_files());
        post_index(h, 2, index::scan_projects(&roots));
        post_index(h, 1, index::scan_uwp());
    });
}

// ---------- Bandeja del sistema ----------

unsafe fn make_tray_icon() -> HICON {
    const N: usize = 32;
    let mut px = vec![0u8; N * N * 4];
    let inside = |x: i32, y: i32| -> bool {
        let r = 7;
        let (n, m) = (N as i32 - 1, N as i32 - 1);
        let cx = if x < r { r } else if x > n - r { n - r } else { x };
        let cy = if y < r { r } else if y > m - r { m - r } else { y };
        (x - cx) * (x - cx) + (y - cy) * (y - cy) <= r * r
    };
    let white = |x: i32, y: i32| -> bool {
        if (8..=11).contains(&y) && (9..=23).contains(&x) {
            return true;
        }
        if (20..=23).contains(&y) && (9..=23).contains(&x) {
            return true;
        }
        if (11..=20).contains(&y) {
            let cx = 22 - (y - 11) * 12 / 9;
            return (cx - 1..=cx + 2).contains(&x);
        }
        false
    };
    for y in 0..N as i32 {
        for x in 0..N as i32 {
            let i = ((y as usize) * N + x as usize) * 4;
            if inside(x, y) {
                let (r, g, b) = if white(x, y) { (255, 255, 255) } else { (88, 101, 242) };
                px[i] = b;
                px[i + 1] = g;
                px[i + 2] = r;
                px[i + 3] = 255;
            }
        }
    }
    let color = CreateBitmap(N as i32, N as i32, 1, 32, Some(px.as_ptr() as *const c_void));
    let mask_bits = vec![0u8; N * N / 8];
    let mask = CreateBitmap(N as i32, N as i32, 1, 1, Some(mask_bits.as_ptr() as *const c_void));
    let info = ICONINFO { fIcon: BOOL(1), xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
    let icon = CreateIconIndirect(&info).unwrap_or_default();
    let _ = DeleteObject(color.into());
    let _ = DeleteObject(mask.into());
    icon
}

unsafe fn tray_add(hwnd: HWND) {
    let mut nid = NOTIFYICONDATAW::default();
    nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = 1;
    nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    nid.uCallbackMessage = WM_TRAY;
    nid.hIcon = make_tray_icon();
    let tip: Vec<u16> = "Zap".encode_utf16().collect();
    nid.szTip[..tip.len()].copy_from_slice(&tip);
    let _ = Shell_NotifyIconW(NIM_ADD, &nid);
}

unsafe fn tray_remove(hwnd: HWND) {
    let mut nid = NOTIFYICONDATAW::default();
    nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = 1;
    let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
}

unsafe fn tray_menu(hwnd: HWND) {
    let Ok(menu) = CreatePopupMenu() else { return };
    let _ = AppendMenuW(menu, MF_STRING, 1, w!("Mostrar"));
    let _ = AppendMenuW(menu, MF_STRING, 2, w!("Abrir carpeta de inicio automático"));
    let _ = AppendMenuW(menu, MF_STRING, 3, w!("Recargar índice"));
    let _ = AppendMenuW(menu, MF_STRING, 4, w!("Abrir configuración"));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(menu, MF_STRING, 5, w!("Salir"));
    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let _ = SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, Some(0), hwnd, None);
    let _ = DestroyMenu(menu);
    match cmd.0 {
        1 => show(hwnd),
        2 => shell_open("shell:startup", None),
        3 => start_index(hwnd),
        4 => {
            let p = index::data_dir().join("config.txt");
            shell_open("notepad.exe", Some(&format!("\"{}\"", p.display())));
        }
        5 => {
            let _ = DestroyWindow(hwnd);
        }
        _ => {}
    }
}

// ---------- Procedimiento de ventana ----------

fn push_text(a: &mut App, s: &str) {
    for ch in s.chars() {
        if !ch.is_control() {
            a.query.push(ch);
        }
    }
    if a.query.chars().count() > 200 {
        a.query = a.query.chars().take(200).collect();
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_HOTKEY => {
            toggle(hwnd);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            if with_app(|a| paint(a, hwnd)).is_none() {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(hwnd, &mut ps);
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) == 0 && IsWindowVisible(hwnd).as_bool() {
                hide(hwnd);
            }
            LRESULT(0)
        }
        WM_CHAR => {
            let c = wparam.0 as u32;
            let mut paste = false;
            with_app(|a| match c {
                8 => {
                    a.query.pop();
                    a.refresh();
                }
                0x7F => {
                    // Ctrl+Backspace: borrar palabra
                    while a.query.ends_with(' ') {
                        a.query.pop();
                    }
                    while !a.query.is_empty() && !a.query.ends_with(' ') {
                        a.query.pop();
                    }
                    a.refresh();
                }
                0x16 => paste = true,
                c if c < 32 => {}
                c => {
                    let u = c as u16;
                    if (0xD800..0xDC00).contains(&u) {
                        a.pending_high = Some(u);
                        return;
                    }
                    let ch = if (0xDC00..0xE000).contains(&u) {
                        match a.pending_high.take() {
                            Some(h) => char::decode_utf16([h, u]).next().and_then(|r| r.ok()),
                            None => None,
                        }
                    } else {
                        char::from_u32(c)
                    };
                    if let Some(ch) = ch {
                        a.query.push(ch);
                        a.refresh();
                    }
                }
            });
            if paste {
                if let Some(t) = clipboard_get(hwnd) {
                    let t = t.lines().next().unwrap_or("").to_string();
                    with_app(|a| {
                        push_text(a, &t);
                        a.refresh();
                    });
                }
            }
            relayout(hwnd);
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            match VIRTUAL_KEY(vk) {
                VK_ESCAPE => hide(hwnd),
                VK_RETURN => execute(hwnd, GetKeyState(VK_CONTROL.0 as i32) < 0),
                VK_DOWN | VK_TAB => {
                    with_app(|a| {
                        if !a.rows.is_empty() {
                            a.sel = (a.sel + 1) % a.rows.len();
                        }
                    });
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                VK_UP => {
                    with_app(|a| {
                        if !a.rows.is_empty() {
                            a.sel = (a.sel + a.rows.len() - 1) % a.rows.len();
                        }
                    });
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                VK_DELETE => {
                    with_app(|a| {
                        a.query.clear();
                        a.refresh();
                    });
                    relayout(hwnd);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let changed = with_app(|a| {
                let top = a.input_h() + a.s(6);
                if y >= top {
                    let i = ((y - top) / a.row_h()) as usize;
                    if i < a.rows.len() && i != a.sel {
                        a.sel = i;
                        return true;
                    }
                }
                false
            })
            .unwrap_or(false);
            if changed {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let hit = with_app(|a| {
                let top = a.input_h() + a.s(6);
                if y >= top {
                    let i = ((y - top) / a.row_h()) as usize;
                    if i < a.rows.len() {
                        a.sel = i;
                        return true;
                    }
                }
                false
            })
            .unwrap_or(false);
            if hit {
                execute(hwnd, false);
            }
            LRESULT(0)
        }
        WM_INDEX => {
            let v = *Box::from_raw(lparam.0 as *mut Vec<index::Entry>);
            with_app(|a| {
                match wparam.0 {
                    0 => a.files = v,
                    2 => a.projects = v,
                    _ => a.uwp = v,
                }
                a.rebuild();
                a.refresh();
            });
            if IsWindowVisible(hwnd).as_bool() {
                relayout(hwnd);
            }
            LRESULT(0)
        }
        WM_TRAY => {
            match (lparam.0 & 0xFFFF) as u32 {
                WM_RBUTTONUP => tray_menu(hwnd),
                WM_LBUTTONUP => toggle(hwnd),
                _ => {}
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            tray_remove(hwnd);
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => {
            if msg != 0 && with_app(|a| a.wm_taskbar == msg).unwrap_or(false) {
                tray_add(hwnd);
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
    }
}

fn main() {
    unsafe { run() }
}

unsafe fn run() {
    let _mutex = CreateMutexW(None, true, w!("Local\\ZapLauncherMutex"));
    if GetLastError() == ERROR_ALREADY_EXISTS {
        return;
    }
    let _ = SetProcessDPIAware();
    let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);

    let app = App::new();
    let (w, h) = (app.width(), app.height());
    let hotkey = app.hotkey;
    APP.with(|a| *a.borrow_mut() = Some(app));

    let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
    let class = w!("ZapLauncherWnd");
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: CS_DROPSHADOW | CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wndproc),
        hInstance: hinst,
        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
        lpszClassName: class,
        ..Default::default()
    };
    RegisterClassExW(&wc);
    let hwnd = match CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
        class,
        w!("Zap"),
        WS_POPUP,
        0,
        0,
        w,
        h,
        None,
        None,
        Some(hinst),
        None,
    ) {
        Ok(h) => h,
        Err(_) => return,
    };
    with_app(|a| a.hwnd = hwnd.0 as isize);

    // Esquinas redondeadas (Windows 11)
    let pref: i32 = 2;
    let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWINDOWATTRIBUTE(33),
        &pref as *const i32 as *const c_void,
        size_of::<i32>() as u32,
    );

    if RegisterHotKey(Some(hwnd), HOTKEY_ID, hotkey.0, hotkey.1).is_err() {
        MessageBoxW(
            None,
            w!("No se pudo registrar el atajo de teclado: otro programa (por ejemplo Flow Launcher o PowerToys) ya lo usa.\n\nCierra ese programa o cambia 'hotkey=' en la configuración (menú del icono de la bandeja → Abrir configuración)."),
            w!("Zap"),
            MB_ICONWARNING | MB_OK,
        );
    }

    tray_add(hwnd);
    start_index(hwnd);

    let mut msg = MSG::default();
    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
        let _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
}