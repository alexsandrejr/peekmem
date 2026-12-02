//! Camada crua: FFI do Windows. O resto da lib so conversa com o SO por aqui.
//!
//!   open(pid)                   -> Handle
//!   read(&Handle, addr, &mut buf)
//!   read_batch(&Handle, &addrs, size, &mut out)
//!   write(&Handle, addr, &buf)
//!   processes()                 -> Vec<(pid, nome)>
//!   pid_by_name(name)           -> Option<u32>
//!   modules(pid)                -> Vec<(nome, base, tamanho)>
//!   regions(&Handle)            -> Vec<(inicio, tamanho, "rwx")>, so as legiveis

use crate::error::{err_at, err_msg, err_os, err_partial};
use pyo3::PyResult;
use std::ffi::c_void;
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_BAD_LENGTH, ERROR_INVALID_PARAMETER, FALSE, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::System::Diagnostics::Debug::{
    ReadProcessMemory, WriteProcessMemory,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Module32FirstW, Module32NextW, Process32FirstW, Process32NextW,
    MODULEENTRY32W, PROCESSENTRY32W, TH32CS_SNAPMODULE, TH32CS_SNAPMODULE32,
    TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Memory::{
    VirtualQueryEx, MEMORY_BASIC_INFORMATION, MEM_COMMIT, PAGE_EXECUTE_READ,
    PAGE_EXECUTE_READWRITE, PAGE_EXECUTE_WRITECOPY, PAGE_GUARD, PAGE_READONLY,
    PAGE_READWRITE, PAGE_WRITECOPY,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_VM_OPERATION, PROCESS_VM_READ,
    PROCESS_VM_WRITE,
};

/// Handle do processo. Fecha sozinho no Drop (sem leak de handle).
pub struct Handle(HANDLE);

// O handle e so um numero opaco do kernel; e seguro mover entre threads.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

pub fn open(pid: u32) -> PyResult<Handle> {
    let access = PROCESS_VM_READ | PROCESS_VM_WRITE | PROCESS_VM_OPERATION
        | PROCESS_QUERY_INFORMATION;
    let h = unsafe { OpenProcess(access, FALSE, pid) };
    if h.is_null() {
        return Err(err_msg(format!(
            "OpenProcess failed for pid {pid} ({}) \
             - check that the process exists and that you have privilege",
            std::io::Error::last_os_error()
        )));
    }
    Ok(Handle(h))
}

/// Le `buf.len()` bytes de `address`. Erro se ler parcial.
#[inline]
pub fn read(h: &Handle, address: usize, buf: &mut [u8]) -> PyResult<()> {
    let mut n: usize = 0;
    let ok = unsafe {
        ReadProcessMemory(
            h.0,
            address as *const c_void,
            buf.as_mut_ptr() as *mut c_void,
            buf.len(),
            &mut n,
        )
    };
    if ok == 0 {
        return Err(err_at("ReadProcessMemory", address));
    }
    if n != buf.len() {
        return Err(err_partial("ReadProcessMemory", address, n, buf.len()));
    }
    Ok(())
}

#[inline]
pub fn write(h: &Handle, address: usize, buf: &[u8]) -> PyResult<()> {
    let mut n: usize = 0;
    let ok = unsafe {
        WriteProcessMemory(
            h.0,
            address as *mut c_void,
            buf.as_ptr() as *const c_void,
            buf.len(),
            &mut n,
        )
    };
    if ok == 0 {
        return Err(err_at("WriteProcessMemory", address));
    }
    if n != buf.len() {
        return Err(err_partial("WriteProcessMemory", address, n, buf.len()));
    }
    Ok(())
}

/// Maior buraco (bytes) entre dois enderecos lidos juntos. Precisa ser menor
/// que uma pagina (4096): assim um buraco nunca contem uma pagina inteira, e
/// o grupo so toca paginas que alguem pediu (nada de guard page por acidente).
const MAX_GAP: usize = 4095;
/// Teto do grupo, pra limitar o buffer temporario.
const MAX_SPAN: usize = 64 * 1024;

/// Le `size` bytes de cada endereco; `out` tem `addrs.len() * size` bytes, na
/// ordem de `addrs`. Windows nao tem leitura vetorizada, entao enderecos
/// proximos sao agrupados numa ReadProcessMemory so e fatiados localmente.
pub fn read_batch(h: &Handle, addrs: &[usize], size: usize, out: &mut [u8]) -> PyResult<()> {
    debug_assert_eq!(out.len(), addrs.len() * size);
    if size == 0 {
        return Ok(());
    }
    let mut order: Vec<usize> = (0..addrs.len()).collect();
    order.sort_unstable_by_key(|&i| addrs[i]);

    let mut tmp = Vec::new();
    let mut first = 0;
    while first < order.len() {
        let start = addrs[order[first]];
        let mut end = start.saturating_add(size);
        let mut last = first + 1;
        while last < order.len() {
            let a = addrs[order[last]];
            // Endereco que estoura o espaco de 64 bits nao agrupa: a leitura
            // individual falha com erro normal.
            let Some(a_end) = a.checked_add(size) else { break };
            if a > end.saturating_add(MAX_GAP) || a_end - start > MAX_SPAN {
                break;
            }
            end = a_end;
            last += 1;
        }
        let group = &order[first..last];
        first = last;

        if group.len() > 1 {
            tmp.resize(end - start, 0);
            if read(h, start, &mut tmp).is_ok() {
                for &i in group {
                    let off = addrs[i] - start;
                    out[i * size..][..size].copy_from_slice(&tmp[off..off + size]);
                }
                continue;
            }
        }
        // Grupo de 1, ou o grupo falhou: le um a um, e o erro sai com o
        // endereco exato do culpado.
        for &i in group {
            read(h, addrs[i], &mut out[i * size..][..size])?;
        }
    }
    Ok(())
}

fn wide_to_string(w: &[u16]) -> String {
    let end = w.iter().position(|&c| c == 0).unwrap_or(w.len());
    String::from_utf16_lossy(&w[..end])
}

/// Todos os processos: (pid, nome do executavel).
pub fn processes() -> PyResult<Vec<(u32, String)>> {
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap == INVALID_HANDLE_VALUE {
        return Err(err_os("CreateToolhelp32Snapshot"));
    }
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;

    let mut out = Vec::new();
    let mut more = unsafe { Process32FirstW(snap, &mut entry) };
    while more != 0 {
        out.push((entry.th32ProcessID, wide_to_string(&entry.szExeFile)));
        more = unsafe { Process32NextW(snap, &mut entry) };
    }
    unsafe { CloseHandle(snap) };
    Ok(out)
}

pub fn pid_by_name(name: &str) -> PyResult<Option<u32>> {
    let found = processes()?.into_iter().find(|(_, exe)| exe.eq_ignore_ascii_case(name));
    Ok(found.map(|(pid, _)| pid))
}

/// Modulos do processo: (nome, base, tamanho).
pub fn modules(pid: u32) -> PyResult<Vec<(String, usize, usize)>> {
    // ERROR_BAD_LENGTH: a lista mudou durante a foto; a documentacao manda repetir.
    let mut tries = 0;
    let snap = loop {
        let snap =
            unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, pid) };
        if snap != INVALID_HANDLE_VALUE {
            break snap;
        }
        tries += 1;
        if unsafe { GetLastError() } != ERROR_BAD_LENGTH || tries > 10 {
            return Err(err_os("CreateToolhelp32Snapshot"));
        }
    };
    let mut entry: MODULEENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of::<MODULEENTRY32W>() as u32;

    let mut out = Vec::new();
    let mut more = unsafe { Module32FirstW(snap, &mut entry) };
    while more != 0 {
        out.push((
            wide_to_string(&entry.szModule),
            entry.modBaseAddr as usize,
            entry.modBaseSize as usize,
        ));
        more = unsafe { Module32NextW(snap, &mut entry) };
    }
    unsafe { CloseHandle(snap) };
    Ok(out)
}

/// Regioes legiveis: (inicio, tamanho, protecao "rwx").
pub fn regions(h: &Handle) -> PyResult<Vec<(usize, usize, String)>> {
    let mut out = Vec::new();
    let mut addr = 0usize;
    loop {
        let mut mbi: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        let n = unsafe {
            VirtualQueryEx(
                h.0,
                addr as *const c_void,
                &mut mbi,
                std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
            )
        };
        if n == 0 {
            // ERROR_INVALID_PARAMETER: passou do fim do espaco de usuario.
            // Qualquer outro erro (ex: processo morreu) e falha de verdade.
            if unsafe { GetLastError() } == ERROR_INVALID_PARAMETER {
                return Ok(out);
            }
            return Err(err_at("VirtualQueryEx", addr));
        }
        let start = mbi.BaseAddress as usize;
        // Guard page fica de fora: ler consome a guarda do processo alvo.
        let prot = match mbi.Protect & 0xFF {
            _ if mbi.State != MEM_COMMIT || mbi.Protect & PAGE_GUARD != 0 => None,
            PAGE_READONLY => Some("r--"),
            PAGE_READWRITE | PAGE_WRITECOPY => Some("rw-"),
            PAGE_EXECUTE_READ => Some("r-x"),
            PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY => Some("rwx"),
            _ => None, // NOACCESS ou so EXECUTE
        };
        if let Some(p) = prot {
            out.push((start, mbi.RegionSize, p.to_string()));
        }
        match start.checked_add(mbi.RegionSize) {
            Some(next) if next > addr => addr = next,
            _ => return Ok(out),
        }
    }
}
