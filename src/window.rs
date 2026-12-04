//! Encontrar janelas, compartilhado pelo overlay e pela entrada.

use pyo3::exceptions::PyRuntimeError;
use pyo3::prelude::*;

use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Coordenadas em pixels reais enquanto vive, sem mudar o DPI do resto do script.
pub struct DpiScope(DPI_AWARENESS_CONTEXT);

impl DpiScope {
    pub fn enter() -> Self {
        Self(unsafe {
            SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)
        })
    }
}

impl Drop for DpiScope {
    fn drop(&mut self) {
        unsafe { SetThreadDpiAwarenessContext(self.0) };
    }
}

/// Janelas visiveis cujo titulo contem `part`, sem diferenciar maiusculas.
fn windows_by_title(part: &str) -> Vec<(String, HWND)> {
    unsafe extern "system" fn visit(h: HWND, lp: LPARAM) -> BOOL {
        unsafe {
            let out = &mut *(lp.0 as *mut Vec<(String, HWND)>);
            let mut buf = [0u16; 512];
            let n = GetWindowTextW(h, &mut buf);
            if n > 0 && IsWindowVisible(h).as_bool() {
                out.push((String::from_utf16_lossy(&buf[..n as usize]), h));
            }
        }
        TRUE
    }
    let mut all: Vec<(String, HWND)> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(visit), LPARAM(&mut all as *mut _ as isize));
    }
    let part = part.to_lowercase();
    all.retain(|(t, _)| t.to_lowercase().contains(&part));
    all
}

/// Maior janela visivel e sem dono de um processo.
fn window_of_pid(pid: u32) -> Option<HWND> {
    window_of_pids(&[pid])
}

/// Maior janela visivel e sem dono entre estes processos.
fn window_of_pids(pids: &[u32]) -> Option<HWND> {
    struct Search<'a> {
        pids: &'a [u32],
        best: Option<(i64, HWND)>,
    }
    unsafe extern "system" fn visit(h: HWND, lp: LPARAM) -> BOOL {
        unsafe {
            let s = &mut *(lp.0 as *mut Search);
            let mut owner_pid = 0;
            GetWindowThreadProcessId(h, Some(&mut owner_pid));
            let mut rc = RECT::default();
            // GetWindow da erro quando nao ha dono, que e o que queremos.
            if s.pids.contains(&owner_pid)
                && IsWindowVisible(h).as_bool()
                && GetWindow(h, GW_OWNER).is_err()
                && GetWindowRect(h, &mut rc).is_ok()
            {
                let size = (rc.right - rc.left) as i64 * (rc.bottom - rc.top) as i64;
                if size > 0 && s.best.is_none_or(|(b, _)| size > b) {
                    s.best = Some((size, h));
                }
            }
        }
        TRUE
    }
    let mut s = Search { pids, best: None };
    unsafe {
        let _ = EnumWindows(Some(visit), LPARAM(&mut s as *mut Search as isize));
    }
    s.best.map(|(_, h)| h)
}

/// Alvo: PID, nome do executavel ("game.exe"), titulo da janela, ou qualquer objeto
/// com `.pid` (`pk.Process`, `subprocess.Popen`).
#[derive(FromPyObject)]
pub enum Target {
    Pid(u32),
    Title(String),
    Process {
        #[pyo3(attribute("pid"))]
        pid: u32,
    },
}

/// O texto termina em ".exe"? Entao pode ser o nome de um processo.
fn exe_name(t: &str) -> bool {
    t.len() > 4 && t.is_char_boundary(t.len() - 4) && t[t.len() - 4..].eq_ignore_ascii_case(".exe")
}

/// Janela do alvo. Com `partial` basta um pedaco do titulo, sem ambiguidade. Um texto
/// terminado em ".exe" e primeiro procurado como processo, e depois como titulo.
pub fn find(target: Target, partial: bool) -> PyResult<HWND> {
    if let Target::Title(t) = &target {
        if exe_name(t) {
            // Pode haver varios (launcher e jogo, varias copias): a maior janela entre eles.
            let pids: Vec<u32> = crate::raw::processes()?
                .into_iter()
                .filter(|(_, exe)| exe.eq_ignore_ascii_case(t))
                .map(|(pid, _)| pid)
                .collect();
            if !pids.is_empty() {
                return window_of_pids(&pids).ok_or_else(|| {
                    PyRuntimeError::new_err(format!("{t} is running but has no visible window"))
                });
            }
        }
    }
    let (found, what) = match target {
        Target::Pid(pid) | Target::Process { pid } => {
            (window_of_pid(pid), format!("no visible window for pid {pid}"))
        }
        Target::Title(t) if partial => {
            let hits = windows_by_title(&t);
            if hits.len() > 1 {
                let titles: Vec<&str> = hits.iter().map(|(t, _)| t.as_str()).collect();
                return Err(PyRuntimeError::new_err(format!(
                    "{t:?} matches {} windows: {titles:?}",
                    hits.len()
                )));
            }
            (hits.first().map(|(_, h)| *h), format!("no window title contains {t:?}"))
        }
        Target::Title(t) => {
            let wide: Vec<u16> = t.encode_utf16().chain([0]).collect();
            // O codigo de erro do FindWindowW nao diz nada util aqui.
            let h = unsafe { FindWindowW(PCWSTR::null(), PCWSTR(wide.as_ptr())) };
            (h.ok(), format!("window {t:?} not found"))
        }
    };
    found.ok_or_else(|| PyRuntimeError::new_err(what))
}

/// (hwnd, pid, classe, titulo)
pub type Info = (isize, u32, String, String);

/// Janelas de topo visiveis, ou todas as filhas (em qualquer nivel) de `parent`.
pub fn list(parent: Option<HWND>) -> Vec<Info> {
    unsafe extern "system" fn visit(h: HWND, lp: LPARAM) -> BOOL {
        unsafe {
            let (all, only_visible) = &mut *(lp.0 as *mut (Vec<Info>, bool));
            if *only_visible && !IsWindowVisible(h).as_bool() {
                return TRUE;
            }
            let (mut class, mut title, mut pid) = ([0u16; 256], [0u16; 512], 0);
            let c = GetClassNameW(h, &mut class).max(0) as usize;
            let t = GetWindowTextW(h, &mut title).max(0) as usize;
            GetWindowThreadProcessId(h, Some(&mut pid));
            all.push((
                h.0 as isize,
                pid,
                String::from_utf16_lossy(&class[..c]),
                String::from_utf16_lossy(&title[..t]),
            ));
        }
        TRUE
    }
    let mut ctx: (Vec<Info>, bool) = (Vec::new(), parent.is_none());
    let lp = LPARAM(&mut ctx as *mut _ as isize);
    unsafe {
        match parent {
            Some(p) => drop(EnumChildWindows(p, Some(visit), lp)),
            None => drop(EnumWindows(Some(visit), lp)),
        }
    }
    ctx.0
}
