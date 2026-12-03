//! Teclado e mouse, com varios jeitos de entregar a entrada.
//!
//! Nenhum jeito serve para toda janela, entao o metodo e escolha de quem chama:
//!   send    -> SendInput com codigo virtual (Windows inteiro, precisa de foco)
//!   scan    -> SendInput so com scan code (DirectInput / Raw Input)
//!   cursor  -> SetCursorPos para mover; o resto como send
//!   post    -> PostMessage na fila da janela (segundo plano)
//!   message -> SendMessage: espera a janela processar
//!   attach  -> post + estado do teclado da thread do alvo (GetKeyState)
//!
//! Esperas e envios rodam sem o GIL. O `Mutex` de cada `Input` mantem inteira a
//! sequencia de um combo, de um clique ou de um arrasto.

use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList, PyTuple};

use windows::core::Error as WinError;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{ClientToScreen, MapWindowPoints};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Controls::EM_REPLACESEL;
use windows::Win32::UI::HiDpi::{
    GetWindowDpiAwarenessContext, SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT,
};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::error::deprecated;
use crate::window::{self, DpiScope, Target};

/// Quanto esperar por uma janela no metodo `message`.
const MESSAGE_TIMEOUT_MS: u32 = 1000;
/// Quanto ficar anexado para o alvo ler a mensagem com o estado trocado.
const ATTACH_SETTLE: Duration = Duration::from_millis(20);
/// Intervalo entre as posicoes de um movimento com duracao.
const MOVE_STEP: Duration = Duration::from_millis(10);

fn err(msg: impl Into<String>) -> PyErr {
    PyRuntimeError::new_err(msg.into())
}

fn bad(msg: impl Into<String>) -> PyErr {
    PyValueError::new_err(msg.into())
}

fn os_err(op: &str) -> PyErr {
    err(format!("{op} failed: {}", WinError::from_win32()))
}

fn hwnd_of(h: isize) -> HWND {
    HWND(h as *mut _)
}

/// Espera que o Ctrl+C interrompe. Chamada sem o GIL.
fn wait(d: Duration) -> PyResult<()> {
    let end = Instant::now() + d;
    loop {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(());
        }
        std::thread::sleep(left.min(Duration::from_millis(50)));
        Python::attach(|py| py.check_signals())?;
    }
}

/// Espera o usuario apertar uma tecla real. So conta um apertar novo: a que ja estava
/// apertada precisa soltar antes.
struct Watch {
    vks: Vec<u16>,
    armed: bool,
}

impl Watch {
    fn new(spec: &KeySpec) -> PyResult<Self> {
        Ok(Self { vks: real_vks(spec)?, armed: false })
    }

    fn poll(&mut self) -> bool {
        let states: Vec<i16> =
            self.vks.iter().map(|&vk| unsafe { GetAsyncKeyState(vk as i32) }).collect();
        let down = states.iter().all(|&s| s < 0);
        if !self.armed {
            self.armed = !down;
            return false;
        }
        // o bit baixo pega um toque rapido entre duas consultas
        down || (states.len() == 1 && states[0] & 1 != 0)
    }
}

const POLL: Duration = Duration::from_millis(10);

/// Espera `d` (None = sem fim) ou ate a tecla: true se foi a tecla. Sem o GIL.
fn wait_watch(watch: &mut Watch, d: Option<Duration>) -> PyResult<bool> {
    let end = d.map(|d| Instant::now() + d);
    loop {
        if watch.poll() {
            return Ok(true);
        }
        let left = end.map_or(POLL, |e| e.saturating_duration_since(Instant::now()));
        if left.is_zero() {
            return Ok(false);
        }
        wait(left.min(POLL))?;
    }
}

fn duration(name: &str, secs: f64) -> PyResult<Duration> {
    // um ano: sobra, e Instant + Duration nao estoura
    if !(0.0..=31_536_000.0).contains(&secs) {
        return Err(bad(format!("invalid {name}: {secs}")));
    }
    Ok(Duration::from_secs_f64(secs))
}

// ---------------------------------------------------------------- metodos ---

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Method {
    Send,
    Scan,
    Cursor,
    Post,
    Message,
    Attach,
}

impl Method {
    fn parse(s: &str) -> PyResult<Self> {
        Ok(match s {
            "send" => Self::Send,
            "scan" => Self::Scan,
            "cursor" => Self::Cursor,
            "post" => Self::Post,
            "message" => Self::Message,
            "attach" => Self::Attach,
            _ => {
                return Err(bad(format!(
                    "unknown method {s:?}: use send, scan, cursor, post, message or attach"
                )))
            }
        })
    }

    /// Vai para o Windows inteiro, e nao para uma janela?
    fn is_global(self) -> bool {
        matches!(self, Self::Send | Self::Scan | Self::Cursor)
    }
}

// ----------------------------------------------------------------- teclas ---

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Key {
    vk: u16,
    /// 0 = a tecla nao tem um scan code simples.
    scan: u16,
    ext: bool,
}

/// (nome, codigo virtual, estendida)
#[rustfmt::skip]
const NAMES: &[(&str, u16, bool)] = &[
    ("ctrl", 0x11, false), ("control", 0x11, false), ("lctrl", 0xA2, false), ("rctrl", 0xA3, true),
    ("shift", 0x10, false), ("lshift", 0xA0, false), ("rshift", 0xA1, false),
    ("alt", 0x12, false), ("lalt", 0xA4, false), ("ralt", 0xA5, true), ("altgr", 0xA5, true),
    ("win", 0x5B, true), ("lwin", 0x5B, true), ("rwin", 0x5C, true), ("apps", 0x5D, true),
    ("enter", 0x0D, false), ("return", 0x0D, false), ("esc", 0x1B, false), ("escape", 0x1B, false),
    ("space", 0x20, false), ("tab", 0x09, false), ("backspace", 0x08, false),
    ("up", 0x26, true), ("down", 0x28, true), ("left", 0x25, true), ("right", 0x27, true),
    ("pageup", 0x21, true), ("pagedown", 0x22, true), ("home", 0x24, true), ("end", 0x23, true),
    ("insert", 0x2D, true), ("delete", 0x2E, true), ("del", 0x2E, true),
    ("capslock", 0x14, false), ("numlock", 0x90, true), ("scrolllock", 0x91, false),
    ("printscreen", 0x2C, true), ("pause", 0x13, false),
    ("numpad_add", 0x6B, false), ("numpad_subtract", 0x6D, false), ("numpad_multiply", 0x6A, false),
    ("numpad_divide", 0x6F, true), ("numpad_decimal", 0x6E, false), ("numpad_enter", 0x0D, true),
    // Numerico com o NumLock desligado: mesmos codigos das setas, sem o bit de estendida.
    ("numpad_up", 0x26, false), ("numpad_down", 0x28, false), ("numpad_left", 0x25, false),
    ("numpad_right", 0x27, false), ("numpad_home", 0x24, false), ("numpad_end", 0x23, false),
    ("numpad_pageup", 0x21, false), ("numpad_pagedown", 0x22, false), ("numpad_clear", 0x0C, false),
    ("numpad_insert", 0x2D, false), ("numpad_delete", 0x2E, false),
    ("volume_mute", 0xAD, true), ("volume_down", 0xAE, true), ("volume_up", 0xAF, true),
    ("media_next", 0xB0, true), ("media_prev", 0xB1, true), ("media_stop", 0xB2, true),
    ("media_play", 0xB3, true),
    ("browser_back", 0xA6, true), ("browser_forward", 0xA7, true),
];

/// So para leitura (`is_pressed`, `wait`, `stop`): os botoes tambem tem codigo virtual.
const MOUSE_NAMES: &[(&str, u16)] = &[
    ("mouse_left", 1),
    ("mouse_right", 2),
    ("mouse_middle", 4),
    ("mouse_x1", 5),
    ("mouse_x2", 6),
];

#[derive(FromPyObject)]
enum KeySpec {
    Vk(u16),
    Name(String),
}

fn key(vk: u16, ext: bool, hkl: HKL) -> Key {
    let scan = match vk {
        0x2C => 0x37, // PrintScreen: o Windows responde o do Alt+PrintScreen
        0x13 => 0,    // Pause: sequencia E1, sem scan code simples
        _ => (unsafe { MapVirtualKeyExW(vk as u32, MAPVK_VK_TO_VSC, hkl) } & 0xFF) as u16,
    };
    Key { vk, scan, ext }
}

fn vk_key(vk: u16, hkl: HKL) -> PyResult<Key> {
    if !(1..=254).contains(&vk) {
        return Err(bad(format!("invalid virtual key: {vk}")));
    }
    // um codigo das setas sem mais nada e a seta, e nao o numerico
    let ext = vk != 0x0D && NAMES.iter().any(|&(_, v, e)| v == vk && e);
    Ok(key(vk, ext, hkl))
}

/// Teclas que escrevem `c` no layout: modificadores primeiro.
fn char_keys(c: char, hkl: HKL) -> Option<Vec<Key>> {
    let mut buf = [0u16; 2];
    let [unit] = *c.encode_utf16(&mut buf) else { return None };
    let r = unsafe { VkKeyScanExW(unit, hkl) };
    let mods = (r >> 8) as u8;
    if r == -1 || mods & !7 != 0 {
        return None;
    }
    let mut out = Vec::new();
    for (bit, vk) in [(2, 0x11), (4, 0x12), (1, 0x10)] {
        if mods & bit != 0 {
            out.push(key(vk, false, hkl));
        }
    }
    out.push(key((r & 0xFF) as u16, false, hkl));
    Some(out)
}

/// Com o Caps Lock ligado, o Shift das letras vale ao contrario.
fn undo_caps(c: char, mut keys: Vec<Key>, hkl: HKL) -> Vec<Key> {
    let caps = unsafe { GetKeyState(0x14) } & 1 != 0;
    if caps && c.is_lowercase() != c.is_uppercase() {
        match keys.iter().position(|k| k.vk == 0x10) {
            Some(i) => drop(keys.remove(i)),
            None => keys.insert(0, key(0x10, false, hkl)),
        }
    }
    keys
}

/// "sc:1e" ou "sc:e048" (hex, com e0 nas estendidas).
fn scan_key(hex: &str, hkl: HKL) -> Option<Key> {
    let code = u16::from_str_radix(hex, 16).ok()?;
    let (ext, scan) = (code >> 8 == 0xE0, code & 0xFF);
    if scan == 0 || (code >> 8 != 0 && !ext) {
        return None;
    }
    let vk = unsafe { MapVirtualKeyExW(code as u32, MAPVK_VSC_TO_VK_EX, hkl) } as u16;
    Some(Key { vk, scan, ext })
}

fn one_key(name: &str, hkl: HKL) -> PyResult<Vec<Key>> {
    let unknown = || bad(format!("unknown key: {name:?}"));
    let mut chars = name.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        // letra e sempre a tecla: "A" nao acrescenta Shift
        let c = if c.is_ascii_alphabetic() { c.to_ascii_lowercase() } else { c };
        return match c {
            ' ' => Ok(vec![key(0x20, false, hkl)]),
            '\n' => Ok(vec![key(0x0D, false, hkl)]),
            '\t' => Ok(vec![key(0x09, false, hkl)]),
            _ => char_keys(c, hkl).ok_or_else(unknown),
        };
    }
    let low = name.to_ascii_lowercase();
    if let Some(&(_, vk, ext)) = NAMES.iter().find(|(n, ..)| *n == low) {
        return Ok(vec![key(vk, ext, hkl)]);
    }
    if let Some(hex) = low.strip_prefix("sc:") {
        return scan_key(hex, hkl).map(|k| vec![k]).ok_or_else(unknown);
    }
    let num = |prefix: &str| low.strip_prefix(prefix).and_then(|n| n.parse::<u16>().ok());
    match (num("f"), num("numpad")) {
        (Some(n @ 1..=24), _) => Ok(vec![key(0x6F + n, false, hkl)]),
        (_, Some(n @ 0..=9)) => Ok(vec![key(0x60 + n, false, hkl)]),
        _ => Err(unknown()),
    }
}

/// "ctrl+shift+a" -> partes. O "+" no fim e a propria tecla: "ctrl++".
fn split_combo(s: &str) -> Vec<&str> {
    match s.strip_suffix('+') {
        Some("") => vec!["+"],
        Some(rest) if rest.ends_with('+') => {
            let head = &rest[..rest.len() - 1];
            head.split('+').map(str::trim).chain(["+"]).collect()
        }
        _ if s == " " => vec![s],
        _ => s.split('+').map(str::trim).collect(),
    }
}

/// Teclas do combo, na ordem de apertar, sem repetir.
fn resolve(spec: &KeySpec, hkl: HKL) -> PyResult<Vec<Key>> {
    let s = match spec {
        KeySpec::Vk(vk) => return Ok(vec![vk_key(*vk, hkl)?]),
        KeySpec::Name(s) => s,
    };
    let mut out: Vec<Key> = Vec::new();
    for part in split_combo(s) {
        for k in one_key(part, hkl)? {
            if !out.contains(&k) {
                out.push(k);
            }
        }
    }
    Ok(out)
}

/// Os modificadores chegam nas mensagens sem o lado (esquerdo/direito).
fn generic_vk(vk: u16) -> u16 {
    match vk {
        0xA0 | 0xA1 => 0x10,
        0xA2 | 0xA3 => 0x11,
        0xA4 | 0xA5 => 0x12,
        _ => vk,
    }
}

/// lParam de WM_KEYDOWN / WM_KEYUP.
fn key_lparam(k: Key, up: bool, was_down: bool, alt: bool) -> u32 {
    1 | (k.scan as u32) << 16
        | (k.ext as u32) << 24
        | (alt as u32) << 29
        | ((was_down || up) as u32) << 30
        | (up as u32) << 31
}

// ------------------------------------------------------------------ mouse ---

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Button {
    Left,
    Right,
    Middle,
    X1,
    X2,
}

impl Button {
    fn parse(s: &str) -> PyResult<Self> {
        Ok(match s {
            "left" => Self::Left,
            "right" => Self::Right,
            "middle" => Self::Middle,
            "x1" => Self::X1,
            "x2" => Self::X2,
            _ => {
                return Err(bad(format!(
                    "unknown button {s:?}: use left, right, middle, x1 or x2"
                )))
            }
        })
    }

    /// Bit MK_* no wParam.
    fn mk(self) -> usize {
        match self {
            Self::Left => 0x01,
            Self::Right => 0x02,
            Self::Middle => 0x10,
            Self::X1 => 0x20,
            Self::X2 => 0x40,
        }
    }

    /// Mensagem de apertar; +1 e soltar, +2 e clique duplo.
    fn message(self) -> u32 {
        match self {
            Self::Left => WM_LBUTTONDOWN,
            Self::Right => WM_RBUTTONDOWN,
            Self::Middle => WM_MBUTTONDOWN,
            Self::X1 | Self::X2 => WM_XBUTTONDOWN,
        }
    }

    /// Numero do botao X (palavra alta do wParam, ou mouseData).
    fn x(self) -> u32 {
        match self {
            Self::X1 => 1,
            Self::X2 => 2,
            _ => 0,
        }
    }

    fn flags(self, up: bool) -> MOUSE_EVENT_FLAGS {
        // o SendInput fala do botao fisico: com os botoes trocados, inverte
        let swapped = unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0;
        let (down, release) = match (self, swapped) {
            (Self::Left, false) | (Self::Right, true) => {
                (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP)
            }
            (Self::Right, false) | (Self::Left, true) => {
                (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP)
            }
            (Self::Middle, _) => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
            _ => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP),
        };
        if up {
            release
        } else {
            down
        }
    }
}

fn send_input(i: INPUT) -> PyResult<()> {
    if unsafe { SendInput(&[i], std::mem::size_of::<INPUT>() as i32) } != 1 {
        return Err(os_err("SendInput"));
    }
    Ok(())
}

fn send_key(vk: u16, scan: u16, flags: KEYBD_EVENT_FLAGS) -> PyResult<()> {
    send_input(INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: VIRTUAL_KEY(vk), wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 },
        },
    })
}

fn send_mouse(dx: i32, dy: i32, data: i32, flags: MOUSE_EVENT_FLAGS) -> PyResult<()> {
    send_input(INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT { dx, dy, mouseData: data as u32, dwFlags: flags, time: 0, dwExtraInfo: 0 },
        },
    })
}

/// Pixel -> escala 0..65536 do SendInput absoluto. Arredonda pra cima porque o
/// Windows arredonda pra baixo na volta.
fn normalize(v: i32, origin: i32, len: i32) -> i32 {
    let len = len.max(1) as i64;
    (((v - origin) as i64 * 65536 + len - 1).div_euclid(len)) as i32
}

fn cursor_pos() -> PyResult<POINT> {
    let _dpi = DpiScope::enter();
    let mut p = POINT::default();
    unsafe { GetCursorPos(&mut p) }.map_err(|_| os_err("GetCursorPos"))?;
    Ok(p)
}

fn move_cursor(p: POINT, m: Method) -> PyResult<()> {
    let _dpi = DpiScope::enter();
    unsafe {
        if m == Method::Cursor {
            return SetCursorPos(p.x, p.y).map_err(|_| os_err("SetCursorPos"));
        }
        let x = normalize(p.x, GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_CXVIRTUALSCREEN));
        let y = normalize(p.y, GetSystemMetrics(SM_YVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN));
        send_mouse(x, y, 0, MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK)
    }
}

/// Coordenadas como a propria janela as ve (DPI dela) enquanto vive.
struct WindowDpi(DPI_AWARENESS_CONTEXT);

impl WindowDpi {
    fn enter(h: HWND) -> Self {
        Self(unsafe { SetThreadDpiAwarenessContext(GetWindowDpiAwarenessContext(h)) })
    }
}

impl Drop for WindowDpi {
    fn drop(&mut self) {
        unsafe { SetThreadDpiAwarenessContext(self.0) };
    }
}

fn client_size(h: HWND) -> (i32, i32) {
    let mut rc = RECT::default();
    let _ = unsafe { GetClientRect(h, &mut rc) };
    (rc.right, rc.bottom)
}

fn point_lparam(p: POINT) -> isize {
    ((p.y as u16 as u32) << 16 | p.x as u16 as u32) as isize
}

// --------------------------------------------------------------- estado ---

struct HeldKey {
    key: Key,
    method: Method,
    /// Janela que recebeu o apertar (0 nos metodos globais).
    hwnd: isize,
}

struct HeldButton {
    button: Button,
    method: Method,
    hwnd: isize,
}

#[derive(Default)]
struct State {
    keys: Vec<HeldKey>,
    buttons: Vec<HeldButton>,
    /// Ultima posicao mandada por mensagem (area cliente do alvo).
    pos: Option<(i32, i32)>,
    /// A ultima tecla por mensagem foi um Alt apertado?
    alt_alone: bool,
}

impl State {
    fn message_key(&self, vk: u16) -> bool {
        self.keys.iter().any(|h| !h.method.is_global() && generic_vk(h.key.vk) == vk)
    }
}

struct Held {
    keys: Vec<(Key, Method)>,
    buttons: Vec<(Button, Method)>,
}

struct Shared {
    /// 0 = sem alvo.
    hwnd: isize,
    child: bool,
    state: Mutex<State>,
}

/// Para soltar tudo quando o Python termina (ver `release_all_inputs`).
static INPUTS: Mutex<Vec<Weak<Shared>>> = Mutex::new(Vec::new());

impl Shared {
    fn target(&self) -> PyResult<HWND> {
        if self.hwnd == 0 {
            return Err(bad("this method needs a target window"));
        }
        let h = hwnd_of(self.hwnd);
        if !unsafe { IsWindow(h) }.as_bool() {
            return Err(err("the target window is closed"));
        }
        Ok(h)
    }

    fn layout(&self) -> HKL {
        unsafe {
            let h = if self.hwnd == 0 { GetForegroundWindow() } else { hwnd_of(self.hwnd) };
            GetKeyboardLayout(GetWindowThreadProcessId(h, None))
        }
    }

    fn is_foreground(&self) -> PyResult<bool> {
        let h = self.target()?;
        unsafe {
            let fg = GetForegroundWindow();
            Ok(!fg.is_invalid() && GetAncestor(fg, GA_ROOTOWNER) == GetAncestor(h, GA_ROOTOWNER))
        }
    }

    /// Com alvo, o SendInput so sai se a tecla for mesmo para ele.
    fn check_foreground(&self) -> PyResult<()> {
        if self.hwnd != 0 && !self.is_foreground()? {
            return Err(err("the target window is not in the foreground: call focus()"));
        }
        Ok(())
    }

    /// Com alvo, o clique real so sai se o cursor estiver sobre ele.
    fn check_under_cursor(&self) -> PyResult<()> {
        if self.hwnd == 0 {
            return Ok(());
        }
        let h = self.target()?;
        let p = cursor_pos()?;
        let _dpi = DpiScope::enter();
        unsafe {
            let over = WindowFromPoint(p);
            if over.is_invalid() || GetAncestor(over, GA_ROOTOWNER) != GetAncestor(h, GA_ROOTOWNER) {
                return Err(err("the target window is not under the cursor: call focus()"));
            }
        }
        Ok(())
    }

    /// Entrega uma mensagem.
    fn deliver(&self, h: HWND, m: Method, msg: u32, wp: usize, lp: isize) -> PyResult<()> {
        unsafe {
            if m == Method::Message {
                SetLastError(WIN32_ERROR(0));
                let r = SendMessageTimeoutW(
                    h,
                    msg,
                    WPARAM(wp),
                    LPARAM(lp),
                    SMTO_ABORTIFHUNG,
                    MESSAGE_TIMEOUT_MS,
                    None,
                );
                if r.0 == 0 {
                    return Err(match GetLastError() {
                        ERROR_SUCCESS | ERROR_TIMEOUT => err("the window did not respond in time"),
                        _ => os_err("SendMessage"),
                    });
                }
                return Ok(());
            }
            PostMessageW(h, msg, WPARAM(wp), LPARAM(lp)).map_err(|_| os_err("PostMessage"))
        }
    }

    // ------------------------------------------------------------ teclado ---

    /// Quem recebe o teclado: o controle com foco dentro do alvo, se houver.
    fn key_window(&self) -> PyResult<HWND> {
        let h = self.target()?;
        if !self.child {
            return Ok(h);
        }
        unsafe {
            let mut gui = GUITHREADINFO {
                cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            let tid = GetWindowThreadProcessId(h, None);
            let focus = match GetGUIThreadInfo(tid, &mut gui) {
                Ok(()) => gui.hwndFocus,
                Err(_) => return Ok(h),
            };
            Ok(if !focus.is_invalid() && IsChild(h, focus).as_bool() { focus } else { h })
        }
    }

    fn key_down(&self, st: &mut State, k: Key, m: Method) -> PyResult<()> {
        let held = st.keys.iter().any(|h| h.key == k && h.method == m);
        let mut to = 0;
        if m.is_global() {
            self.check_foreground()?;
            send_vk(k, m, false)?;
        } else {
            let h = self.key_window()?;
            to = h.0 as isize;
            self.key_message(st, h, k, m, false, held)?;
        }
        if !held {
            st.keys.push(HeldKey { key: k, method: m, hwnd: to });
        }
        Ok(())
    }

    /// Solta mesmo fora do foco: o que foi apertado nao pode ficar preso.
    fn key_up(&self, st: &mut State, k: Key, m: Method) -> PyResult<()> {
        let held = st.keys.iter().position(|h| h.key == k && h.method == m);
        let to = held.map(|i| st.keys.remove(i).hwnd);
        if m.is_global() {
            return send_vk(k, m, true);
        }
        let h = match to {
            Some(h) => hwnd_of(h),
            None => self.key_window()?,
        };
        self.key_message(st, h, k, m, true, true)
    }

    fn key_message(
        &self,
        st: &mut State,
        h: HWND,
        k: Key,
        m: Method,
        up: bool,
        was_down: bool,
    ) -> PyResult<()> {
        let vk = generic_vk(k.vk);
        let is_alt = vk == 0x12;
        let alt = st.message_key(0x12) || (is_alt && !up);
        let sys = if is_alt && up {
            st.alt_alone // Alt solto sem outra tecla no meio
        } else {
            (alt && !st.message_key(0x11)) || vk == 0x79 // F10 tambem e do sistema
        };
        st.alt_alone = is_alt && !up;
        let msg = match (sys, up) {
            (false, false) => WM_KEYDOWN,
            (false, true) => WM_KEYUP,
            (true, false) => WM_SYSKEYDOWN,
            (true, true) => WM_SYSKEYUP,
        };
        let lp = key_lparam(k, up, was_down, alt && !(is_alt && up)) as i32 as isize;
        if m == Method::Attach {
            // o estado some ao desanexar: manda todas as seguradas de novo
            let mut down: Vec<u16> = st
                .keys
                .iter()
                .filter(|h| h.method == Method::Attach)
                .map(|h| h.key.vk)
                .collect();
            if !up {
                down.push(k.vk);
            }
            return with_thread_keys(h, &down, k.vk, || self.deliver(h, m, msg, vk as usize, lp));
        }
        self.deliver(h, m, msg, vk as usize, lp)
    }

    /// Aperta em ordem, espera, solta na ordem contraria (mesmo se algo falhar).
    fn press(&self, keys: &[Key], m: Method, hold: Duration, gap: Duration) -> PyResult<()> {
        let mut st = self.state.lock().unwrap();
        // o que ja estava segurado continua segurado depois
        let held: Vec<Key> = st.keys.iter().filter(|h| h.method == m).map(|h| h.key).collect();
        let mut down = Vec::new();
        let mut res = Ok(());
        for &k in keys {
            if held.contains(&k) && keys.len() > 1 && is_modifier(k) {
                continue;
            }
            if !down.is_empty() {
                res = wait(gap);
            }
            res = res.and_then(|()| self.key_down(&mut st, k, m));
            if res.is_err() {
                break;
            }
            down.push(k);
        }
        if res.is_ok() {
            // tecla sozinha: outras threads podem usar este Input durante a espera
            if keys.len() == 1 {
                drop(st);
                res = wait(hold);
                st = self.state.lock().unwrap();
            } else {
                res = wait(hold);
            }
        }
        for (i, &k) in down.iter().rev().enumerate() {
            if i > 0 && res.is_ok() {
                res = wait(gap);
            }
            let up = self.key_up(&mut st, k, m);
            res = res.and(up);
        }
        res
    }

    /// O que esta apertado agora.
    fn held(&self) -> Held {
        let st = self.state.lock().unwrap();
        Held {
            keys: st.keys.iter().map(|h| (h.key, h.method)).collect(),
            buttons: st.buttons.iter().map(|b| (b.button, b.method)).collect(),
        }
    }

    /// Solta o que nao estava apertado em `before`.
    fn release_since(&self, before: &Held) {
        let mut st = self.state.lock().unwrap();
        let keys: Vec<_> = st.keys.iter().map(|h| (h.key, h.method)).collect();
        let buttons: Vec<_> = st.buttons.iter().map(|b| (b.button, b.method)).collect();
        for &(b, m) in buttons.iter().rev().filter(|b| !before.buttons.contains(b)) {
            let _ = self.button_up(&mut st, b, m);
        }
        for &(k, m) in keys.iter().rev().filter(|k| !before.keys.contains(k)) {
            let _ = self.key_up(&mut st, k, m);
        }
    }

    /// Um caractere pronto, sem passar pelo layout.
    fn unicode(&self, unit: u16, m: Method) -> PyResult<()> {
        let _st = self.state.lock().unwrap();
        if m.is_global() {
            self.check_foreground()?;
            send_key(0, unit, KEYEVENTF_UNICODE)?;
            return send_key(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP);
        }
        self.deliver(self.key_window()?, m, WM_CHAR, unit as usize, 1)
    }

    // -------------------------------------------------------------- mouse ---

    /// Area cliente do alvo (ou tela, sem alvo) -> tela.
    fn to_screen(&self, (x, y): (i32, i32)) -> PyResult<POINT> {
        let mut p = POINT { x, y };
        if self.hwnd != 0 {
            let h = self.target()?;
            let _dpi = DpiScope::enter();
            if unsafe { IsIconic(h) }.as_bool() {
                return Err(err("the target window is minimized: call focus()"));
            }
            if !unsafe { ClientToScreen(h, &mut p) }.as_bool() {
                return Err(os_err("ClientToScreen"));
            }
        }
        Ok(p)
    }

    /// Janela e ponto (nas coordenadas dela) de uma mensagem de mouse.
    fn mouse_window(&self, st: &State, (x, y): (i32, i32)) -> PyResult<(HWND, POINT)> {
        let h = self.target()?;
        let real = {
            let _dpi = DpiScope::enter();
            client_size(h)
        };
        let _dpi = WindowDpi::enter(h);
        let own = client_size(h);
        // janela sem suporte a DPI enxerga a area em outra escala
        let scale = |v: i32, own: i32, real: i32| match real {
            r if r > 0 && r != own => (v as i64 * own as i64 / r as i64) as i32,
            _ => v,
        };
        let mut p = POINT { x: scale(x, own.0, real.0), y: scale(y, own.1, real.1) };
        // com um botao apertado, quem recebeu o apertar recebe o resto
        if let Some(b) = st.buttons.iter().find(|b| !b.method.is_global()) {
            let to = hwnd_of(b.hwnd);
            map_point(h, to, &mut p);
            return Ok((to, p));
        }
        let mut cur = h;
        loop {
            let flags = CWP_SKIPINVISIBLE | CWP_SKIPDISABLED | CWP_SKIPTRANSPARENT;
            let next = unsafe { ChildWindowFromPointEx(cur, p, flags) };
            if !self.child || next.is_invalid() || next == cur {
                break;
            }
            map_point(cur, next, &mut p);
            cur = next;
        }
        Ok((cur, p))
    }

    fn mouse_keys(&self, st: &State) -> usize {
        let mut mk = st
            .buttons
            .iter()
            .filter(|b| !b.method.is_global())
            .fold(0, |a, b| a | b.button.mk());
        for (vk, bit) in [(0x10, 0x04), (0x11, 0x08)] {
            if st.message_key(vk) {
                mk |= bit;
            }
        }
        mk
    }

    fn move_to(&self, st: &mut State, p: (i32, i32), m: Method) -> PyResult<()> {
        if m.is_global() {
            return move_cursor(self.to_screen(p)?, m);
        }
        let (h, at) = self.mouse_window(st, p)?;
        self.deliver(h, m, WM_MOUSEMOVE, self.mouse_keys(st), point_lparam(at))?;
        st.pos = Some(p);
        Ok(())
    }

    /// Move em linha reta durante `time`.
    fn glide(&self, st: &mut State, to: (i32, i32), m: Method, time: Duration) -> PyResult<()> {
        let from = if m.is_global() {
            let (c, o) = (cursor_pos()?, self.to_screen((0, 0))?);
            (c.x - o.x, c.y - o.y)
        } else {
            st.pos.unwrap_or(to)
        };
        let n = (time.as_millis() / MOVE_STEP.as_millis()).clamp(1, 1_000_000) as u32;
        for i in 1..=n {
            let at = |a: i32, b: i32| a + ((b as i64 - a as i64) * i as i64 / n as i64) as i32;
            if !time.is_zero() {
                wait(time / n)?;
            }
            self.move_to(st, (at(from.0, to.0), at(from.1, to.1)), m)?;
        }
        Ok(())
    }

    fn position(&self, st: &State) -> PyResult<(i32, i32)> {
        st.pos.ok_or_else(|| bad("x and y are required: no position was sent to this window yet"))
    }

    fn button_down(&self, st: &mut State, b: Button, m: Method, double: bool) -> PyResult<()> {
        if m.is_global() {
            self.check_under_cursor()?;
            send_mouse(0, 0, b.x() as i32, b.flags(false))?;
            if !st.buttons.iter().any(|h| h.button == b && h.method == m) {
                st.buttons.push(HeldButton { button: b, method: m, hwnd: 0 });
            }
            return Ok(());
        }
        let (h, at) = self.mouse_window(st, self.position(st)?)?;
        let wp = self.mouse_keys(st) | b.mk() | (b.x() as usize) << 16;
        let dbl = double && unsafe { GetClassLongW(h, GCL_STYLE) } & CS_DBLCLKS.0 != 0;
        let msg = b.message() + if dbl { 2 } else { 0 };
        self.deliver(h, m, msg, wp, point_lparam(at))?;
        if !st.buttons.iter().any(|h| h.button == b && h.method == m) {
            st.buttons.push(HeldButton { button: b, method: m, hwnd: h.0 as isize });
        }
        Ok(())
    }

    fn button_up(&self, st: &mut State, b: Button, m: Method) -> PyResult<()> {
        let held = st.buttons.iter().position(|h| h.button == b && h.method == m);
        if m.is_global() {
            if let Some(i) = held {
                st.buttons.remove(i);
            }
            return send_mouse(0, 0, b.x() as i32, b.flags(true));
        }
        // a janela sai daqui antes de tirar o botao da lista
        let dest = self.position(st).and_then(|p| self.mouse_window(st, p));
        if let Some(i) = held {
            st.buttons.remove(i);
        }
        let (h, at) = dest?;
        let wp = self.mouse_keys(st) | (b.x() as usize) << 16;
        self.deliver(h, m, b.message() + 1, wp, point_lparam(at))
    }

    fn click(
        &self,
        at: Option<(i32, i32)>,
        b: Button,
        m: Method,
        count: u32,
        hold: Duration,
        interval: Duration,
    ) -> PyResult<()> {
        let mut st = self.state.lock().unwrap();
        if let Some(p) = at {
            self.move_to(&mut st, p, m)?;
        }
        for i in 0..count {
            if i > 0 {
                wait(interval)?;
            }
            self.button_down(&mut st, b, m, i % 2 == 1)?;
            let held = wait(hold);
            let up = self.button_up(&mut st, b, m);
            held.and(up)?;
        }
        Ok(())
    }

    fn drag(
        &self,
        points: &[(i32, i32)],
        b: Button,
        m: Method,
        time: Duration,
        hold: Duration,
    ) -> PyResult<()> {
        // o tempo se divide pelo comprimento de cada trecho
        let dist = |p: &[(i32, i32)]| {
            ((p[1].0 - p[0].0) as f64).hypot((p[1].1 - p[0].1) as f64)
        };
        let total: f64 = points.windows(2).map(dist).sum();
        let mut st = self.state.lock().unwrap();
        self.move_to(&mut st, points[0], m)?;
        self.button_down(&mut st, b, m, false)?;
        let mut moved = wait(hold);
        for part in points.windows(2) {
            let share = if total > 0.0 { dist(part) / total } else { 1.0 };
            moved = moved.and_then(|()| self.glide(&mut st, part[1], m, time.mul_f64(share)));
        }
        let moved = moved.and_then(|()| wait(hold));
        let up = self.button_up(&mut st, b, m);
        moved.and(up)
    }

    fn scroll(&self, at: Option<(i32, i32)>, delta: i32, horizontal: bool, m: Method) -> PyResult<()> {
        let mut st = self.state.lock().unwrap();
        if let Some(p) = at {
            self.move_to(&mut st, p, m)?;
        }
        if m.is_global() {
            self.check_under_cursor()?;
            let flags = if horizontal { MOUSEEVENTF_HWHEEL } else { MOUSEEVENTF_WHEEL };
            return send_mouse(0, 0, delta, flags);
        }
        let (h, mut p) = self.mouse_window(&st, self.position(&st)?)?;
        {
            // a roda e a unica mensagem de mouse em coordenadas de tela
            let _dpi = WindowDpi::enter(h);
            let _ = unsafe { ClientToScreen(h, &mut p) };
        }
        let msg = if horizontal { WM_MOUSEHWHEEL } else { WM_MOUSEWHEEL };
        // palavra alta com sinal: cabe em 16 bits (conferido em quem chama)
        let wp = ((delta as i16 as u16 as usize) << 16) | self.mouse_keys(&st);
        self.deliver(h, m, msg, wp, point_lparam(p))
    }

    /// Solta tudo. Devolve a primeira falha, mas tenta todos.
    fn release_all(&self) -> PyResult<()> {
        let mut st = self.state.lock().unwrap();
        let mut res = Ok(());
        while let Some(b) = st.buttons.last().map(|b| (b.button, b.method)) {
            res = res.and(self.button_up(&mut st, b.0, b.1));
        }
        while let Some(k) = st.keys.last().map(|h| (h.key, h.method)) {
            res = res.and(self.key_up(&mut st, k.0, k.1));
        }
        res
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        let _ = self.release_all(); // o alvo pode ja ter fechado
    }
}

fn is_modifier(k: Key) -> bool {
    matches!(generic_vk(k.vk), 0x10..=0x12 | 0x5B | 0x5C)
}

fn map_point(from: HWND, to: HWND, p: &mut POINT) {
    if from != to {
        unsafe { MapWindowPoints(from, to, std::slice::from_mut(p)) };
    }
}

fn send_vk(k: Key, m: Method, up: bool) -> PyResult<()> {
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if k.ext {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    if m == Method::Scan {
        if k.scan == 0 {
            return Err(bad(format!("key {:#04x} has no scan code: use method=\"send\"", k.vk)));
        }
        return send_key(0, k.scan, flags | KEYEVENTF_SCANCODE);
    }
    send_key(k.vk, k.scan, flags)
}

/// Roda `post` com o estado de teclado da thread da janela (o que GetKeyState le)
/// trocado: `down` apertadas, `changed` solta se nao estiver entre elas.
fn with_thread_keys(
    h: HWND,
    down: &[u16],
    changed: u16,
    post: impl FnOnce() -> PyResult<()>,
) -> PyResult<()> {
    unsafe {
        let (me, them) = (GetCurrentThreadId(), GetWindowThreadProcessId(h, None));
        let own = me == them;
        if !own && !AttachThreadInput(me, them, TRUE).as_bool() {
            return Err(os_err("AttachThreadInput"));
        }
        let mut ks = [0u8; 256];
        let mut res = GetKeyboardState(&mut ks);
        if res.is_ok() {
            let mut set = |vk: u16, v: u8| {
                let side = match vk {
                    0x10 => 0xA0,
                    0x11 => 0xA2,
                    0x12 => 0xA4,
                    _ => vk,
                };
                for k in [vk, generic_vk(vk), side] {
                    let k = &mut ks[k as usize];
                    *k = (*k & 1) | v; // o bit 0 e o Caps/NumLock ligado
                }
            };
            set(changed, 0);
            down.iter().for_each(|&vk| set(vk, 0x80));
            res = SetKeyboardState(&ks);
        }
        let res = res.map_err(|_| os_err("SetKeyboardState")).and_then(|()| post());
        if res.is_ok() {
            std::thread::sleep(ATTACH_SETTLE);
        }
        if !own {
            let _ = AttachThreadInput(me, them, FALSE);
        }
        res
    }
}

// ----------------------------------------------------------------- Python ---

/// Arredonda uma coordenada. Cabe em 16 bits, que e o que as mensagens levam.
fn coord(v: f64) -> PyResult<i32> {
    if !(-32768.0..=32767.0).contains(&v) {
        return Err(bad(format!("invalid coordinate: {v}")));
    }
    Ok(v.round() as i32)
}

fn point(x: Option<f64>, y: Option<f64>) -> PyResult<Option<(i32, i32)>> {
    match (x, y) {
        (Some(x), Some(y)) => Ok(Some((coord(x)?, coord(y)?))),
        (None, None) => Ok(None),
        _ => Err(bad("give both x and y, or neither")),
    }
}

/// Codigo virtual de um botao, para ler o mouse de verdade.
fn button_vk(b: Button) -> u16 {
    match b {
        Button::Left => 1,
        Button::Right => 2,
        Button::Middle => 4,
        Button::X1 => 5,
        Button::X2 => 6,
    }
}

fn is_down(vks: &[u16]) -> bool {
    vks.iter().all(|&vk| unsafe { GetAsyncKeyState(vk as i32) } < 0)
}

fn wait_vks(py: Python<'_>, vks: Vec<u16>, timeout: Option<f64>) -> PyResult<bool> {
    let timeout = timeout.map(|t| duration("timeout", t)).transpose()?;
    let mut watch = Watch { vks, armed: false };
    py.detach(|| wait_watch(&mut watch, timeout))
}

/// O que `Input`, `Mouse` e `Keyboard` dividem: o alvo e o metodo padrao.
#[derive(Clone)]
struct Core {
    shared: Arc<Shared>,
    method: Method,
}

impl Core {
    fn method(&self, m: Option<&str>) -> PyResult<Method> {
        let m = m.map_or(Ok(self.method), Method::parse)?;
        if !m.is_global() {
            self.shared.target()?;
        }
        Ok(m)
    }

    fn keys(&self, spec: &KeySpec) -> PyResult<Vec<Key>> {
        resolve(spec, self.shared.layout())
    }

    fn is_focused(&self) -> PyResult<bool> {
        self.shared.is_foreground()
    }

    fn focus(&self, py: Python<'_>, timeout: f64) -> PyResult<()> {
        let timeout = duration("timeout", timeout)?;
        let sh = &self.shared;
        py.detach(|| {
            let root = unsafe { GetAncestor(sh.target()?, GA_ROOT) };
            let end = Instant::now() + timeout;
            loop {
                if sh.is_foreground()? && !unsafe { IsIconic(root) }.as_bool() {
                    return Ok(());
                }
                unsafe {
                    if IsIconic(root).as_bool() {
                        let _ = ShowWindowAsync(root, SW_RESTORE);
                    }
                    if !SetForegroundWindow(root).as_bool() {
                        // so quem tem o foco pode passa-lo: junta-se a thread dele
                        let me = GetCurrentThreadId();
                        let them = GetWindowThreadProcessId(GetForegroundWindow(), None);
                        if them != 0 && them != me && AttachThreadInput(me, them, TRUE).as_bool() {
                            let _ = SetForegroundWindow(root);
                            let _ = AttachThreadInput(me, them, FALSE);
                        }
                    }
                }
                if sh.is_foreground()? {
                    return Ok(());
                }
                if Instant::now() >= end {
                    return Err(err("Windows refused to bring the target to the foreground"));
                }
                wait(Duration::from_millis(30))?;
            }
        })
    }

    fn fake_focus(&self, py: Python<'_>) -> PyResult<()> {
        let sh = &self.shared;
        py.detach(|| {
            let h = sh.target()?;
            for (msg, wp) in [(WM_ACTIVATEAPP, 1), (WM_ACTIVATE, 1), (WM_SETFOCUS, 0)] {
                sh.deliver(h, Method::Message, msg, wp, 0)?;
            }
            Ok(())
        })
    }

    // ---------------------------------------------------------------- teclado

    fn press(&self, py: Python<'_>, key: KeySpec, hold: f64, method: Option<&str>, gap: f64) -> PyResult<()> {
        let (m, hold) = (self.method(method)?, duration("hold_time", hold)?);
        let gap = duration("gap", gap)?;
        let keys = self.keys(&key)?;
        py.detach(|| self.shared.press(&keys, m, hold, gap))
    }

    /// `ret` e o que o `with ... as x` recebe.
    fn hold(&self, key: KeySpec, method: Option<&str>, ret: Py<PyAny>) -> PyResult<Hold> {
        Ok(Hold {
            shared: self.shared.clone(),
            ret,
            keys: self.keys(&key)?,
            method: self.method(method)?,
            pressed: Mutex::default(),
        })
    }

    fn key_down(&self, py: Python<'_>, key: KeySpec, method: Option<&str>) -> PyResult<()> {
        let m = self.method(method)?;
        let keys = self.keys(&key)?;
        let sh = &self.shared;
        py.detach(|| {
            let mut st = sh.state.lock().unwrap();
            for (i, &k) in keys.iter().enumerate() {
                if let Err(e) = sh.key_down(&mut st, k, m) {
                    for &k in keys[..i].iter().rev() {
                        let _ = sh.key_up(&mut st, k, m);
                    }
                    return Err(e);
                }
            }
            Ok(())
        })
    }

    fn key_up(&self, py: Python<'_>, key: KeySpec, method: Option<&str>) -> PyResult<()> {
        let m = self.method(method)?;
        let keys = self.keys(&key)?;
        let sh = &self.shared;
        py.detach(|| {
            let mut st = sh.state.lock().unwrap();
            let mut res = Ok(());
            for &k in keys.iter().rev() {
                res = res.and(sh.key_up(&mut st, k, m));
            }
            res
        })
    }

    fn write(&self, py: Python<'_>, text: &str, interval: f64, mode: &str, method: Option<&str>) -> PyResult<()> {
        let (m, interval) = (self.method(method)?, duration("interval", interval)?);
        let sh = &self.shared;
        let hkl = sh.layout();
        match mode {
            "replace" | "settext" => {
                if text.contains('\0') {
                    return Err(bad("text contains a null character"));
                }
                let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
                return py.detach(|| {
                    let _st = sh.state.lock().unwrap();
                    let h = sh.key_window()?;
                    let (msg, wp) = if mode == "replace" { (EM_REPLACESEL, 1) } else { (WM_SETTEXT, 0) };
                    // o ponteiro so vale durante a chamada: tem que ser sincrono
                    sh.deliver(h, Method::Message, msg, wp, wide.as_ptr() as isize)
                });
            }
            "char" | "keys" => {}
            _ => return Err(bad(format!("unknown mode {mode:?}: use char, keys, replace or settext"))),
        }
        // resolve tudo antes: um caractere sem tecla nao deixa o texto pela metade
        enum Item {
            Keys(Vec<Key>),
            Units(Vec<u16>),
        }
        let text = text.replace("\r\n", "\n");
        let mut items = Vec::new();
        for c in text.chars() {
            let control = match c {
                '\n' | '\r' => Some("enter"),
                '\t' => Some("tab"),
                _ => None,
            };
            items.push(match control {
                Some(name) if mode == "keys" || m.is_global() => Item::Keys(one_key(name, hkl)?),
                Some(_) => Item::Units(vec![if c == '\t' { 9 } else { 13 }]),
                None if mode == "keys" => {
                    let keys = char_keys(c, hkl).ok_or_else(|| {
                        bad(format!("no key types {c:?} in this keyboard layout: use mode=\"char\""))
                    })?;
                    Item::Keys(undo_caps(c, keys, hkl))
                }
                None => Item::Units(c.encode_utf16(&mut [0; 2]).to_vec()),
            });
        }
        py.detach(|| {
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    wait(interval)?;
                }
                match item {
                    Item::Keys(keys) => sh.press(keys, m, Duration::ZERO, Duration::ZERO)?,
                    Item::Units(units) => {
                        for &u in units {
                            sh.unicode(u, m)?;
                        }
                    }
                }
                if i % 256 == 255 {
                    Python::attach(|py| py.check_signals())?;
                }
            }
            Ok(())
        })
    }

    // ------------------------------------------------------------------ mouse

    /// Cursor na area cliente do alvo (na tela, sem alvo).
    fn position(&self) -> PyResult<(i32, i32)> {
        let c = cursor_pos()?;
        if self.shared.hwnd == 0 {
            return Ok((c.x, c.y));
        }
        let o = self.shared.to_screen((0, 0))?;
        Ok((c.x - o.x, c.y - o.y))
    }

    fn move_to(&self, py: Python<'_>, x: f64, y: f64, duration: f64, method: Option<&str>) -> PyResult<()> {
        let (m, time) = (self.method(method)?, self::duration("duration", duration)?);
        let p = (coord(x)?, coord(y)?);
        let sh = &self.shared;
        py.detach(|| sh.glide(&mut sh.state.lock().unwrap(), p, m, time))
    }

    fn move_by(&self, py: Python<'_>, dx: i32, dy: i32, duration: f64) -> PyResult<()> {
        let time = self::duration("duration", duration)?;
        py.detach(|| {
            let _st = self.shared.state.lock().unwrap();
            let n = (time.as_millis() / MOVE_STEP.as_millis()).clamp(1, 1_000_000) as i64;
            let mut sent = (0, 0);
            for i in 1..=n {
                if !time.is_zero() {
                    wait(time / n as u32)?;
                }
                self.shared.check_foreground()?;
                // pelo total ja andado: os arredondamentos nao se acumulam
                let at = ((dx as i64 * i / n) as i32, (dy as i64 * i / n) as i32);
                if at != sent || n == 1 {
                    send_mouse(at.0 - sent.0, at.1 - sent.1, 0, MOUSEEVENTF_MOVE)?;
                }
                sent = at;
            }
            Ok(())
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn click(
        &self,
        py: Python<'_>,
        x: Option<f64>,
        y: Option<f64>,
        button: &str,
        count: u32,
        hold: f64,
        interval: f64,
        method: Option<&str>,
    ) -> PyResult<()> {
        let (m, b, p) = (self.method(method)?, Button::parse(button)?, point(x, y)?);
        let (hold, interval) = (duration("hold_time", hold)?, duration("interval", interval)?);
        py.detach(|| self.shared.click(p, b, m, count, hold, interval))
    }

    fn button_down(&self, py: Python<'_>, x: Option<f64>, y: Option<f64>, button: &str, method: Option<&str>) -> PyResult<()> {
        let (m, b, p) = (self.method(method)?, Button::parse(button)?, point(x, y)?);
        let sh = &self.shared;
        py.detach(|| {
            let mut st = sh.state.lock().unwrap();
            if let Some(p) = p {
                sh.move_to(&mut st, p, m)?;
            }
            sh.button_down(&mut st, b, m, false)
        })
    }

    fn button_up(&self, py: Python<'_>, x: Option<f64>, y: Option<f64>, button: &str, method: Option<&str>) -> PyResult<()> {
        let (m, b, p) = (self.method(method)?, Button::parse(button)?, point(x, y)?);
        let sh = &self.shared;
        py.detach(|| {
            let mut st = sh.state.lock().unwrap();
            let moved = p.map_or(Ok(()), |p| sh.move_to(&mut st, p, m));
            let up = sh.button_up(&mut st, b, m);
            moved.and(up)
        })
    }

    fn drag(
        &self,
        py: Python<'_>,
        points: Vec<(f64, f64)>,
        button: &str,
        duration: f64,
        hold: f64,
        method: Option<&str>,
    ) -> PyResult<()> {
        let (m, b) = (self.method(method)?, Button::parse(button)?);
        let (time, hold) = (self::duration("duration", duration)?, self::duration("hold_time", hold)?);
        if points.len() < 2 {
            return Err(bad("drag_path needs at least 2 points"));
        }
        let points = points
            .into_iter()
            .map(|(x, y)| Ok((coord(x)?, coord(y)?)))
            .collect::<PyResult<Vec<_>>>()?;
        py.detach(|| self.shared.drag(&points, b, m, time, hold))
    }

    fn scroll(
        &self,
        py: Python<'_>,
        amount: f64,
        x: Option<f64>,
        y: Option<f64>,
        horizontal: bool,
        method: Option<&str>,
    ) -> PyResult<()> {
        let (m, p) = (self.method(method)?, point(x, y)?);
        let delta = amount * 120.0;
        if !(-32768.0..=32767.0).contains(&delta) {
            return Err(bad(format!("invalid scroll amount: {amount}")));
        }
        py.detach(|| self.shared.scroll(p, delta.round() as i32, horizontal, m))
    }
}

/// Mouse de uma janela (`alvo.mouse`) ou do Windows inteiro (`peekmem.mouse`).
/// Coordenadas: pixels da area cliente do alvo, ou da tela sem alvo.
#[pyclass(module = "peekmem", frozen)]
pub struct Mouse {
    core: Core,
}

#[pymethods]
impl Mouse {
    /// Clica. Sem x e y, onde o mouse esta (ou na ultima posicao mandada).
    #[pyo3(signature = (x = None, y = None, button = "left", count = 1, hold_time = 0.06, interval = 0.06, method = None))]
    #[allow(clippy::too_many_arguments)]
    fn click(
        &self,
        py: Python<'_>,
        x: Option<f64>,
        y: Option<f64>,
        button: &str,
        count: u32,
        hold_time: f64,
        interval: f64,
        method: Option<&str>,
    ) -> PyResult<()> {
        self.core.click(py, x, y, button, count, hold_time, interval, method)
    }

    /// Aperta o botao (e segura).
    #[pyo3(signature = (x = None, y = None, button = "left", method = None))]
    fn down(&self, py: Python<'_>, x: Option<f64>, y: Option<f64>, button: &str, method: Option<&str>) -> PyResult<()> {
        self.core.button_down(py, x, y, button, method)
    }

    /// Solta o botao.
    #[pyo3(signature = (x = None, y = None, button = "left", method = None))]
    fn up(&self, py: Python<'_>, x: Option<f64>, y: Option<f64>, button: &str, method: Option<&str>) -> PyResult<()> {
        self.core.button_up(py, x, y, button, method)
    }

    /// Move ate (x, y). Com `duration`, vai aos poucos.
    #[pyo3(signature = (x, y, duration = 0.0, method = None))]
    fn r#move(&self, py: Python<'_>, x: f64, y: f64, duration: f64, method: Option<&str>) -> PyResult<()> {
        self.core.move_to(py, x, y, duration, method)
    }

    /// Move o mouse de verdade a partir de onde esta (camera de jogo).
    #[pyo3(signature = (dx, dy, duration = 0.0))]
    fn move_by(&self, py: Python<'_>, dx: i32, dy: i32, duration: f64) -> PyResult<()> {
        self.core.move_by(py, dx, dy, duration)
    }

    /// Aperta em `start`, vai ate `end` e solta: `drag((0, 0), (200, 90))`.
    #[pyo3(signature = (start, end, button = "left", duration = 0.2, hold_time = 0.06, method = None))]
    #[allow(clippy::too_many_arguments)]
    fn drag(
        &self,
        py: Python<'_>,
        start: (f64, f64),
        end: (f64, f64),
        button: &str,
        duration: f64,
        hold_time: f64,
        method: Option<&str>,
    ) -> PyResult<()> {
        self.core.drag(py, vec![start, end], button, duration, hold_time, method)
    }

    /// Arrasta passando por todos os pontos, sem soltar no meio.
    #[pyo3(signature = (points, button = "left", duration = 0.2, hold_time = 0.06, method = None))]
    fn drag_path(
        &self,
        py: Python<'_>,
        points: Vec<(f64, f64)>,
        button: &str,
        duration: f64,
        hold_time: f64,
        method: Option<&str>,
    ) -> PyResult<()> {
        self.core.drag(py, points, button, duration, hold_time, method)
    }

    /// Roda do mouse: positivo sobe (ou vai para a direita, com `horizontal`).
    #[pyo3(signature = (amount, x = None, y = None, horizontal = false, method = None))]
    fn scroll(
        &self,
        py: Python<'_>,
        amount: f64,
        x: Option<f64>,
        y: Option<f64>,
        horizontal: bool,
        method: Option<&str>,
    ) -> PyResult<()> {
        self.core.scroll(py, amount, x, y, horizontal, method)
    }

    /// Onde o cursor esta: na area cliente do alvo, ou na tela sem alvo.
    #[getter]
    fn position(&self) -> PyResult<(i32, i32)> {
        self.core.position()
    }

    /// O botao esta apertado de verdade agora?
    #[pyo3(signature = (button = "left"))]
    fn is_pressed(&self, button: &str) -> PyResult<bool> {
        Ok(is_down(&[button_vk(Button::parse(button)?)]))
    }

    /// Espera voce apertar o botao. False se o tempo acabar antes.
    #[pyo3(signature = (button = "left", timeout = None))]
    fn wait(&self, py: Python<'_>, button: &str, timeout: Option<f64>) -> PyResult<bool> {
        wait_vks(py, vec![button_vk(Button::parse(button)?)], timeout)
    }

    fn __repr__(&self) -> String {
        match self.core.shared.hwnd {
            0 => "<peekmem.Mouse (whole screen)>".into(),
            h => format!("<peekmem.Mouse hwnd={h:#x}>"),
        }
    }
}

/// Teclado de uma janela (`alvo.keyboard`) ou do Windows inteiro (`peekmem.keyboard`).
/// Tecla: "a", "f1", "ctrl+shift+a", "sc:1e" (scan code) ou codigo virtual.
#[pyclass(module = "peekmem", frozen)]
pub struct Keyboard {
    core: Core,
}

#[pymethods]
impl Keyboard {
    /// Aperta e solta uma tecla ou combo. `gap`: pausa entre as teclas do combo.
    #[pyo3(signature = (key, hold_time = 0.06, method = None, gap = 0.0))]
    fn press(&self, py: Python<'_>, key: KeySpec, hold_time: f64, method: Option<&str>, gap: f64) -> PyResult<()> {
        self.core.press(py, key, hold_time, method, gap)
    }

    /// Aperta (e segura).
    #[pyo3(signature = (key, method = None))]
    fn down(&self, py: Python<'_>, key: KeySpec, method: Option<&str>) -> PyResult<()> {
        self.core.key_down(py, key, method)
    }

    /// Solta.
    #[pyo3(signature = (key, method = None))]
    fn up(&self, py: Python<'_>, key: KeySpec, method: Option<&str>) -> PyResult<()> {
        self.core.key_up(py, key, method)
    }

    /// `with alvo.keyboard.hold("shift"):` segura durante o bloco e solta no fim.
    #[pyo3(signature = (key, method = None))]
    fn hold(slf: &Bound<'_, Self>, key: KeySpec, method: Option<&str>) -> PyResult<Hold> {
        slf.get().core.hold(key, method, slf.clone().into_any().unbind())
    }

    /// Digita um texto. `mode`: "char" (caractere pronto), "keys" (teclas do
    /// layout), "replace" (insere num campo padrao) ou "settext" (troca o texto).
    #[pyo3(signature = (text, interval = 0.0, mode = "char", method = None))]
    fn write(&self, py: Python<'_>, text: &str, interval: f64, mode: &str, method: Option<&str>) -> PyResult<()> {
        self.core.write(py, text, interval, mode, method)
    }

    /// A tecla (ou o combo inteiro) esta apertada de verdade agora?
    fn is_pressed(&self, key: KeySpec) -> PyResult<bool> {
        Ok(is_down(&real_vks(&key)?))
    }

    /// Espera voce apertar a tecla. False se o tempo acabar antes. Se ela ja
    /// estava apertada, precisa soltar antes.
    #[pyo3(signature = (key, timeout = None))]
    fn wait(&self, py: Python<'_>, key: KeySpec, timeout: Option<f64>) -> PyResult<bool> {
        wait_vks(py, real_vks(&key)?, timeout)
    }

    fn __repr__(&self) -> String {
        match self.core.shared.hwnd {
            0 => "<peekmem.Keyboard (whole system)>".into(),
            h => format!("<peekmem.Keyboard hwnd={h:#x}>"),
        }
    }
}

/// Teclado e mouse para uma janela (ou para o Windows inteiro, sem alvo).
#[pyclass(module = "peekmem", frozen)]
pub struct Input {
    core: Core,
    mouse: Py<Mouse>,
    keyboard: Py<Keyboard>,
}

impl Input {
    fn create(
        py: Python<'_>,
        target: Option<Target>,
        method: Option<&str>,
        hwnd: Option<isize>,
        partial: bool,
        child: bool,
    ) -> PyResult<Self> {
        let hwnd = match (target, hwnd) {
            (Some(_), Some(_)) => return Err(bad("give target or hwnd, not both")),
            (Some(t), None) => window::find(t, partial)?.0 as isize,
            (None, Some(h)) if unsafe { IsWindow(hwnd_of(h)) }.as_bool() => h,
            (None, Some(h)) => return Err(err(format!("window {h:#x} not found"))),
            (None, None) => 0,
        };
        let method = match method {
            Some(m) => Method::parse(m)?,
            None if hwnd == 0 => Method::Send,
            None => Method::Post,
        };
        if hwnd == 0 && !method.is_global() {
            return Err(bad("this method needs a target window"));
        }
        let shared = Arc::new(Shared { hwnd, child, state: Mutex::default() });
        {
            let mut all = INPUTS.lock().unwrap();
            all.retain(|w| w.strong_count() > 0);
            all.push(Arc::downgrade(&shared));
        }
        let core = Core { shared, method };
        Ok(Self {
            mouse: Py::new(py, Mouse { core: core.clone() })?,
            keyboard: Py::new(py, Keyboard { core: core.clone() })?,
            core,
        })
    }

    /// Confere todos os passos antes de rodar o primeiro.
    fn parse_steps<'py>(
        slf: &Bound<'py, Self>,
        steps: &[Bound<'py, PyAny>],
        method: Option<&str>,
    ) -> PyResult<Vec<Step<'py>>> {
        let (py, this) = (slf.py(), slf.get());
        this.core.method(method)?;
        let kwargs = |name: &str| -> PyResult<Option<Bound<'py, PyDict>>> {
            match method {
                Some(m) if name != "mouse.move_by" => {
                    let d = PyDict::new(py);
                    d.set_item("method", m)?;
                    Ok(Some(d))
                }
                _ => Ok(None),
            }
        };
        let (mouse, keyboard) = (this.mouse.bind(py).as_any(), this.keyboard.bind(py).as_any());
        let mut out = Vec::new();
        for step in steps {
            if let Ok(key) = step.extract::<String>() {
                this.core.keys(&KeySpec::Name(key))?;
                let args = PyTuple::new(py, [step])?;
                out.push(Step::Call(keyboard.getattr("press")?, args, kwargs("keyboard.press")?));
            } else if let Ok(call) = step.cast::<PyTuple>() {
                let given = call.get_item(0).and_then(|n| n.extract::<String>()).unwrap_or_default();
                let mut args = call.get_slice(1, call.len());
                let mut name = given.as_str();
                if let Some(&(old, new)) = OLD_STEPS.iter().find(|(old, _)| *old == given) {
                    deprecated(py, &format!("the step name {old:?}"), &format!("{new:?}"))?;
                    if old == "drag" && args.len() >= 4 {
                        // (x1, y1, x2, y2, ...) -> ((x1, y1), (x2, y2), ...)
                        let start = PyTuple::new(py, [args.get_item(0)?, args.get_item(1)?])?;
                        let end = PyTuple::new(py, [args.get_item(2)?, args.get_item(3)?])?;
                        let mut items = vec![start.into_any(), end.into_any()];
                        items.extend(args.iter().skip(4));
                        args = PyTuple::new(py, items)?;
                    }
                    name = new;
                }
                let Some((obj, attr)) = name.split_once('.').filter(|_| STEP_CALLS.contains(&name)) else {
                    return Err(bad(format!("unknown step {step}: use {}", STEP_CALLS.join(", "))));
                };
                let target = if obj == "mouse" { mouse } else { keyboard };
                out.push(Step::Call(target.getattr(attr)?, args, kwargs(name)?));
            } else if let Ok(secs) = step.extract::<f64>() {
                out.push(Step::Pause(duration("pause", secs)?));
            } else if step.is_callable() {
                out.push(Step::Func(step.clone()));
            } else {
                return Err(bad(format!(
                    "invalid step {step}: use a key, a pause in seconds, (\"mouse.click\", x, y) or a function"
                )));
            }
        }
        Ok(out)
    }

    fn run_steps(slf: &Bound<'_, Self>, steps: &[Step<'_>]) -> PyResult<()> {
        let (py, sh) = (slf.py(), &slf.get().core.shared);
        let before = py.detach(|| sh.held());
        for step in steps {
            let res = match step {
                Step::Pause(d) => py.detach(|| wait(*d)),
                Step::Call(f, args, kwargs) => f.call(args, kwargs.as_ref()).map(|_| ()),
                Step::Func(f) => f.call0().map(|_| ()),
            };
            if res.is_err() {
                py.detach(|| sh.release_since(&before));
                return res;
            }
        }
        Ok(())
    }
}

/// Metodos que podem ser passo de `sequence` e `repeat`: ("mouse.click", 10, 20).
const STEP_CALLS: &[&str] = &[
    "keyboard.press", "keyboard.down", "keyboard.up", "keyboard.write", "mouse.click",
    "mouse.down", "mouse.up", "mouse.move", "mouse.move_by", "mouse.drag", "mouse.drag_path",
    "mouse.scroll",
];

/// Nomes de passo da 0.7.0 (saem na 0.9.0).
const OLD_STEPS: &[(&str, &str)] = &[
    ("press", "keyboard.press"), ("key_down", "keyboard.down"), ("key_up", "keyboard.up"),
    ("write", "keyboard.write"), ("click", "mouse.click"), ("mouse_down", "mouse.down"),
    ("mouse_up", "mouse.up"), ("move_to", "mouse.move"), ("move_rel", "mouse.move_by"),
    ("drag", "mouse.drag"), ("drag_path", "mouse.drag_path"), ("scroll", "mouse.scroll"),
];

enum Step<'py> {
    Pause(Duration),
    Call(Bound<'py, PyAny>, Bound<'py, PyTuple>, Option<Bound<'py, PyDict>>),
    Func(Bound<'py, PyAny>),
}

/// O que `keyboard.hold` devolve, para usar com `with`.
#[pyclass(module = "peekmem", frozen)]
pub struct Hold {
    shared: Arc<Shared>,
    /// O que o `with ... as x` recebe.
    ret: Py<PyAny>,
    keys: Vec<Key>,
    method: Method,
    /// O que cada `with` aberto apertou (pode ser usado um dentro do outro).
    pressed: Mutex<Vec<Vec<Key>>>,
}

#[pymethods]
impl Hold {
    fn __enter__(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        let sh = &self.shared;
        py.detach(|| {
            let mut st = sh.state.lock().unwrap();
            let mut mine = Vec::new();
            for &k in &self.keys {
                // o que ja estava apertado nao e nosso: continua apertado no fim
                if st.keys.iter().any(|h| h.key == k && h.method == self.method) {
                    continue;
                }
                if let Err(e) = sh.key_down(&mut st, k, self.method) {
                    for &k in mine.iter().rev() {
                        let _ = sh.key_up(&mut st, k, self.method);
                    }
                    return Err(e);
                }
                mine.push(k);
            }
            self.pressed.lock().unwrap().push(mine);
            Ok(())
        })?;
        Ok(self.ret.clone_ref(py))
    }

    #[pyo3(signature = (*_args))]
    fn __exit__(&self, py: Python<'_>, _args: &Bound<'_, PyTuple>) -> PyResult<()> {
        let sh = &self.shared;
        py.detach(|| {
            let mut st = sh.state.lock().unwrap();
            let mine = self.pressed.lock().unwrap().pop().unwrap_or_default();
            let mut res = Ok(());
            for &k in mine.iter().rev() {
                // release_all no meio do bloco ja pode ter soltado
                if st.keys.iter().any(|h| h.key == k && h.method == self.method) {
                    res = res.and(sh.key_up(&mut st, k, self.method));
                }
            }
            res
        })
    }
}

#[pymethods]
impl Input {
    /// `target`: titulo (str) ou PID (int); ou `hwnd` direto; ou nada, para o
    /// Windows inteiro. `child`: entregar ao controle certo dentro da janela.
    #[new]
    #[pyo3(signature = (target = None, method = None, *, hwnd = None, partial = false, child = true))]
    fn new(
        py: Python<'_>,
        target: Option<Target>,
        method: Option<&str>,
        hwnd: Option<isize>,
        partial: bool,
        child: bool,
    ) -> PyResult<Self> {
        Self::create(py, target, method, hwnd, partial, child)
    }

    /// O mouse desta janela: `alvo.mouse.click(10, 20)`.
    #[getter]
    fn mouse(&self, py: Python<'_>) -> Py<Mouse> {
        self.mouse.clone_ref(py)
    }

    /// O teclado desta janela: `alvo.keyboard.press("f1")`.
    #[getter]
    fn keyboard(&self, py: Python<'_>) -> Py<Keyboard> {
        self.keyboard.clone_ref(py)
    }

    /// Janela alvo, ou None.
    #[getter]
    fn hwnd(&self) -> Option<isize> {
        (self.core.shared.hwnd != 0).then_some(self.core.shared.hwnd)
    }

    /// O alvo esta em primeiro plano (com o foco)?
    #[getter]
    fn is_focused(&self) -> PyResult<bool> {
        self.core.is_focused()
    }

    /// Traz o alvo para o primeiro plano (restaura se minimizado).
    #[pyo3(signature = (timeout = 1.0))]
    fn focus(&self, py: Python<'_>, timeout: f64) -> PyResult<()> {
        self.core.focus(py, timeout)
    }

    /// Diz a janela que ela tem o foco, sem mudar o foco de verdade.
    fn fake_focus(&self, py: Python<'_>) -> PyResult<()> {
        self.core.fake_focus(py)
    }

    /// Passos em ordem: "ctrl+a" (tecla ou combo), 0.5 (pausa em segundos),
    /// ("mouse.click", 10, 20) ou uma funcao sem parametros. Se um passo falhar,
    /// solta o que a sequencia deixou apertado.
    #[pyo3(signature = (steps, method = None))]
    fn sequence(slf: &Bound<'_, Self>, steps: Vec<Bound<'_, PyAny>>, method: Option<&str>) -> PyResult<()> {
        let steps = Self::parse_steps(slf, &steps, method)?;
        Self::run_steps(slf, &steps)
    }

    /// Repete um passo (ou uma lista deles) `times` vezes, ou ate a tecla real `stop`.
    /// Devolve quantas vezes rodou.
    #[pyo3(signature = (step, times = None, interval = 0.1, stop = None, method = None))]
    fn repeat(
        slf: &Bound<'_, Self>,
        step: &Bound<'_, PyAny>,
        times: Option<u64>,
        interval: f64,
        stop: Option<KeySpec>,
        method: Option<&str>,
    ) -> PyResult<u64> {
        if times.is_none() && stop.is_none() {
            return Err(bad("give times, stop or both"));
        }
        let interval = duration("interval", interval)?;
        let steps = match step.cast::<PyList>() {
            Ok(list) => list.iter().collect(),
            Err(_) => vec![step.clone()],
        };
        let steps = Self::parse_steps(slf, &steps, method)?;
        let mut watch = stop.as_ref().map(Watch::new).transpose()?;
        if let Some(w) = &mut watch {
            w.poll();
        }
        let py = slf.py();
        let mut done = 0;
        while times.is_none_or(|t| done < t) {
            if done > 0 || watch.is_some() {
                let time = if done > 0 { interval } else { Duration::ZERO };
                let stopped = py.detach(|| match &mut watch {
                    Some(w) => wait_watch(w, Some(time)),
                    None => wait(time).map(|()| false),
                })?;
                if stopped {
                    break;
                }
            }
            py.check_signals()?;
            Self::run_steps(slf, &steps)?;
            done += 1;
        }
        Ok(done)
    }

    /// Solta todas as teclas e botoes que este Input apertou.
    fn release_all(&self, py: Python<'_>) -> PyResult<()> {
        py.detach(|| self.core.shared.release_all())
    }

    fn __enter__(slf: Py<Self>) -> Py<Self> {
        slf
    }

    #[pyo3(signature = (*_args))]
    fn __exit__(&self, py: Python<'_>, _args: &Bound<'_, PyTuple>) -> PyResult<()> {
        self.release_all(py)
    }

    // ------------------------------------ nomes antigos (saem na 0.9.0) ---

    #[getter]
    fn is_foreground(&self, py: Python<'_>) -> PyResult<bool> {
        deprecated(py, "Input.is_foreground", "Input.is_focused")?;
        self.core.is_focused()
    }

    #[pyo3(signature = (timeout = 1.0))]
    fn activate(&self, py: Python<'_>, timeout: f64) -> PyResult<()> {
        deprecated(py, "Input.activate()", "Input.focus()")?;
        self.core.focus(py, timeout)
    }

    #[pyo3(signature = (key, hold = 0.06, method = None, gap = 0.0))]
    fn press(&self, py: Python<'_>, key: KeySpec, hold: f64, method: Option<&str>, gap: f64) -> PyResult<()> {
        deprecated(py, "Input.press()", "Input.keyboard.press()")?;
        self.core.press(py, key, hold, method, gap)
    }

    #[pyo3(signature = (key, method = None))]
    fn hold(slf: &Bound<'_, Self>, key: KeySpec, method: Option<&str>) -> PyResult<Hold> {
        deprecated(slf.py(), "Input.hold()", "Input.keyboard.hold()")?;
        slf.get().core.hold(key, method, slf.clone().into_any().unbind())
    }

    #[pyo3(signature = (key, method = None))]
    fn key_down(&self, py: Python<'_>, key: KeySpec, method: Option<&str>) -> PyResult<()> {
        deprecated(py, "Input.key_down()", "Input.keyboard.down()")?;
        self.core.key_down(py, key, method)
    }

    #[pyo3(signature = (key, method = None))]
    fn key_up(&self, py: Python<'_>, key: KeySpec, method: Option<&str>) -> PyResult<()> {
        deprecated(py, "Input.key_up()", "Input.keyboard.up()")?;
        self.core.key_up(py, key, method)
    }

    #[pyo3(signature = (text, interval = 0.0, mode = "char", method = None))]
    fn write(&self, py: Python<'_>, text: &str, interval: f64, mode: &str, method: Option<&str>) -> PyResult<()> {
        deprecated(py, "Input.write()", "Input.keyboard.write()")?;
        self.core.write(py, text, interval, mode, method)
    }

    #[pyo3(signature = (x, y, duration = 0.0, method = None))]
    fn move_to(&self, py: Python<'_>, x: f64, y: f64, duration: f64, method: Option<&str>) -> PyResult<()> {
        deprecated(py, "Input.move_to()", "Input.mouse.move()")?;
        self.core.move_to(py, x, y, duration, method)
    }

    #[pyo3(signature = (dx, dy, duration = 0.0))]
    fn move_rel(&self, py: Python<'_>, dx: i32, dy: i32, duration: f64) -> PyResult<()> {
        deprecated(py, "Input.move_rel()", "Input.mouse.move_by()")?;
        self.core.move_by(py, dx, dy, duration)
    }

    #[pyo3(signature = (x = None, y = None, button = "left", count = 1, hold = 0.06, interval = 0.06, method = None))]
    #[allow(clippy::too_many_arguments)]
    fn click(
        &self,
        py: Python<'_>,
        x: Option<f64>,
        y: Option<f64>,
        button: &str,
        count: u32,
        hold: f64,
        interval: f64,
        method: Option<&str>,
    ) -> PyResult<()> {
        deprecated(py, "Input.click()", "Input.mouse.click()")?;
        self.core.click(py, x, y, button, count, hold, interval, method)
    }

    #[pyo3(signature = (x = None, y = None, button = "left", method = None))]
    fn mouse_down(&self, py: Python<'_>, x: Option<f64>, y: Option<f64>, button: &str, method: Option<&str>) -> PyResult<()> {
        deprecated(py, "Input.mouse_down()", "Input.mouse.down()")?;
        self.core.button_down(py, x, y, button, method)
    }

    #[pyo3(signature = (x = None, y = None, button = "left", method = None))]
    fn mouse_up(&self, py: Python<'_>, x: Option<f64>, y: Option<f64>, button: &str, method: Option<&str>) -> PyResult<()> {
        deprecated(py, "Input.mouse_up()", "Input.mouse.up()")?;
        self.core.button_up(py, x, y, button, method)
    }

    #[pyo3(signature = (x1, y1, x2, y2, button = "left", duration = 0.2, hold = 0.06, method = None))]
    #[allow(clippy::too_many_arguments)]
    fn drag(
        &self,
        py: Python<'_>,
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
        button: &str,
        duration: f64,
        hold: f64,
        method: Option<&str>,
    ) -> PyResult<()> {
        deprecated(py, "Input.drag(x1, y1, x2, y2)", "Input.mouse.drag((x1, y1), (x2, y2))")?;
        self.core.drag(py, vec![(x1, y1), (x2, y2)], button, duration, hold, method)
    }

    #[pyo3(signature = (points, button = "left", duration = 0.2, hold = 0.06, method = None))]
    fn drag_path(
        &self,
        py: Python<'_>,
        points: Vec<(f64, f64)>,
        button: &str,
        duration: f64,
        hold: f64,
        method: Option<&str>,
    ) -> PyResult<()> {
        deprecated(py, "Input.drag_path()", "Input.mouse.drag_path()")?;
        self.core.drag(py, points, button, duration, hold, method)
    }

    #[pyo3(signature = (amount, x = None, y = None, horizontal = false, method = None))]
    fn scroll(
        &self,
        py: Python<'_>,
        amount: f64,
        x: Option<f64>,
        y: Option<f64>,
        horizontal: bool,
        method: Option<&str>,
    ) -> PyResult<()> {
        deprecated(py, "Input.scroll()", "Input.mouse.scroll()")?;
        self.core.scroll(py, amount, x, y, horizontal, method)
    }
}

/// Codigos virtuais do combo, ou do botao do mouse ("mouse_left").
fn real_vks(spec: &KeySpec) -> PyResult<Vec<u16>> {
    if let KeySpec::Name(n) = spec {
        if let Some((_, vk)) = MOUSE_NAMES.iter().find(|(m, _)| m == n) {
            return Ok(vec![*vk]);
        }
    }
    let hkl = unsafe { GetKeyboardLayout(GetWindowThreadProcessId(GetForegroundWindow(), None)) };
    Ok(resolve(spec, hkl)?.iter().map(|k| k.vk).collect())
}

/// Nome antigo de `keyboard.is_pressed` / `mouse.is_pressed`.
#[pyfunction]
fn key_pressed(py: Python<'_>, key: KeySpec) -> PyResult<bool> {
    deprecated(py, "key_pressed()", "keyboard.is_pressed() or mouse.is_pressed()")?;
    Ok(is_down(&real_vks(&key)?))
}

/// Nome antigo de `keyboard.wait` / `mouse.wait`.
#[pyfunction]
#[pyo3(signature = (key, timeout = None))]
fn wait_key(py: Python<'_>, key: KeySpec, timeout: Option<f64>) -> PyResult<bool> {
    deprecated(py, "wait_key()", "keyboard.wait() or mouse.wait()")?;
    wait_vks(py, real_vks(&key)?, timeout)
}

/// Nome antigo de `mouse.position`.
#[pyfunction]
fn mouse_pos(py: Python<'_>) -> PyResult<(i32, i32)> {
    deprecated(py, "mouse_pos()", "mouse.position")?;
    cursor_pos().map(|p| (p.x, p.y))
}

/// Janelas visiveis, ou os controles dentro de `parent`: (hwnd, pid, classe, titulo).
#[pyfunction]
#[pyo3(signature = (parent = None))]
fn list_windows(parent: Option<isize>) -> Vec<window::Info> {
    window::list(parent.map(hwnd_of))
}

/// Chamada pelo atexit: nada pode ficar apertado depois que o Python termina.
#[pyfunction]
fn release_all_inputs(py: Python<'_>) {
    py.detach(|| {
        let all: Vec<_> = INPUTS.lock().unwrap().iter().filter_map(Weak::upgrade).collect();
        for sh in all {
            let _ = sh.release_all();
        }
    });
}

pub fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    m.add_class::<Input>()?;
    m.add_class::<Mouse>()?;
    m.add_class::<Keyboard>()?;
    // `peekmem.mouse` e `peekmem.keyboard`: o Windows inteiro, sem alvo
    let system = Input::create(py, None, None, None, false, true)?;
    m.add("mouse", system.mouse)?;
    m.add("keyboard", system.keyboard)?;
    m.add_function(wrap_pyfunction!(key_pressed, m)?)?;
    m.add_function(wrap_pyfunction!(wait_key, m)?)?;
    m.add_function(wrap_pyfunction!(mouse_pos, m)?)?;
    m.add_function(wrap_pyfunction!(list_windows, m)?)?;
    py.import("atexit")?
        .call_method1("register", (wrap_pyfunction!(release_all_inputs, m)?,))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combos() {
        assert_eq!(split_combo("a"), ["a"]);
        assert_eq!(split_combo("ctrl+shift+a"), ["ctrl", "shift", "a"]);
        assert_eq!(split_combo("+"), ["+"]);
        assert_eq!(split_combo("ctrl++"), ["ctrl", "+"]);
        assert_eq!(split_combo("ctrl + a"), ["ctrl", "a"]);
        assert_eq!(split_combo(" "), [" "]);
    }

    #[test]
    fn lparam_bits() {
        let up = Key { vk: 0x26, scan: 0x48, ext: true };
        assert_eq!(key_lparam(up, false, false, false), 0x0148_0001);
        assert_eq!(key_lparam(up, false, true, false), 0x4148_0001);
        assert_eq!(key_lparam(up, true, true, false), 0xC148_0001);
        assert_eq!(key_lparam(up, false, false, true), 0x2148_0001);
        assert_eq!(point_lparam(POINT { x: -1, y: 2 }), 0x0002_FFFF);
    }

    #[test]
    fn absolute_is_exact() {
        for (origin, len) in [(0, 1920), (-1920, 3840), (0, 2560), (-100, 5461)] {
            for v in origin..origin + len {
                let n = normalize(v, origin, len) as i64;
                assert_eq!((n * len as i64 / 65536) as i32 + origin, v);
            }
        }
    }
}
