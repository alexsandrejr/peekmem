"""Teste da captura e do estado da janela (precisa de desktop): abre uma janela pintada com
cores conhecidas, coberta por outra, e confere tamanho, pixels, vazamento de GDI, e o
client_size, is_minimized e exists ao mudar o tamanho, minimizar, restaurar e fechar."""
import ctypes, subprocess, sys, time
from ctypes import wintypes as wt
import peekmem as pk

TITLE = "peekmem capture target"
TARGET = f"""
import ctypes
ctypes.windll.user32.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))
import tkinter as tk
r = tk.Tk(); r.title({TITLE!r}); r.geometry('400x300+200+200')
c = tk.Canvas(r, highlightthickness=0, bd=0, bg='#0000ff'); c.pack(fill='both', expand=True)
c.create_rectangle(0, 0, 200, 3000, fill='#ff0000', width=0)
c.create_rectangle(10, 10, 30, 30, fill='#00ff00', width=0)
# outra janela por cima: a captura nao pode depender do que esta na tela
cover = tk.Toplevel(r); cover.title('cover'); cover.overrideredirect(True); cover.geometry('500x400+150+150')
cover.configure(bg='#808080'); cover.attributes('-topmost', True)
r.mainloop()
"""
P = ctypes.c_void_p
u, k = ctypes.windll.user32, ctypes.windll.kernel32
u.SetThreadDpiAwarenessContext.restype = P
u.SetThreadDpiAwarenessContext.argtypes = [P]
u.SetThreadDpiAwarenessContext(-4)
u.FindWindowW.restype = P
u.FindWindowW.argtypes = [wt.LPCWSTR, wt.LPCWSTR]
u.GetClientRect.argtypes = [P, P]
u.ShowWindow.argtypes = [P, ctypes.c_int]
u.SetWindowPos.argtypes = [P, P] + [ctypes.c_int] * 4 + [wt.UINT]
k.GetCurrentProcess.restype = P
u.GetGuiResources.argtypes = [P, wt.DWORD]

ok = fail = 0
def check(name, got, want):
    global ok, fail
    good = got == want
    ok, fail = ok + good, fail + (not good)
    print(f"  {'PASS' if good else 'FAIL'}  {name:<34} got={got!r} want={want!r}")

def raises(name, exc, f):
    try:
        f()
        check(name, "sem excecao", exc.__name__)
    except exc as e:
        check(name, exc.__name__, exc.__name__)
        print("        ->", e)

def client(h):
    rc = wt.RECT()
    u.GetClientRect(h, ctypes.byref(rc))
    return rc.right, rc.bottom

def bgr(shot, x, y):
    w, h, data = shot
    i = (y * w + x) * 4
    return tuple(data[i:i + 3])

def gdi():
    return u.GetGuiResources(k.GetCurrentProcess(), 0)

RED, BLUE, GREEN = (0, 0, 255), (255, 0, 0), (0, 255, 0)  # BGR
SWP = 0x0002 | 0x0004 | 0x0010  # NOMOVE | NOZORDER | NOACTIVATE

proc = subprocess.Popen([sys.executable, "-c", TARGET])
try:
    for _ in range(100):
        tgt = u.FindWindowW(None, TITLE)
        if tgt: break
        time.sleep(0.05)
    time.sleep(0.8)
    alvo = pk.Input(hwnd=tgt)

    print("[captura]")
    shot = alvo.capture()
    w, h, data = shot
    check("tamanho = GetClientRect", (w, h), client(tgt))
    check("bytes = w*h*4", len(data), w * h * 4)
    check("tipo", type(data).__name__, "bytearray")
    check("pixel vermelho (100, 150)", bgr(shot, 100, 150), RED)
    check("pixel azul (300, 150)", bgr(shot, 300, 150), BLUE)
    check("pixel verde (20, 20)", bgr(shot, 20, 20), GREEN)
    check("borda (0, 0) vermelha", bgr(shot, 0, 0), RED)
    check("canto (w-1, h-1) azul", bgr(shot, w - 1, h - 1), BLUE)
    mv = memoryview(data)
    check("buffer de 1 byte por item", (mv.itemsize, mv.nbytes), (1, w * h * 4))

    print("[regiao]")
    r = alvo.capture(region=(10, 10, 20, 20))
    check("regiao: tamanho", r[:2], (20, 20))
    check("regiao: toda verde", set(tuple(r[2][i:i + 3]) for i in range(0, len(r[2]), 4)), {GREEN})
    r = alvo.capture(region=(190, 100, 20, 1))
    check("regiao: vermelho | azul", (bgr(r, 9, 0), bgr(r, 10, 0)), (RED, BLUE))
    r = alvo.capture(region=(w - 10, h - 5, 100, 100))
    check("regiao cortada na borda", r[:2], (10, 5))
    r = alvo.capture(region=(-5, -5, 10, 10))
    check("regiao negativa cortada", (r[:2], bgr(r, 0, 0)), ((5, 5), RED))
    raises("regiao fora da janela", ValueError, lambda: alvo.capture(region=(w, 0, 5, 5)))
    raises("regiao de largura 0", ValueError, lambda: alvo.capture(region=(0, 0, 0, 5)))

    print("[desempenho e GDI]")
    for _ in range(5): alvo.capture()
    before = gdi()
    t = time.perf_counter()
    for _ in range(1000): alvo.capture()
    dt = (time.perf_counter() - t) / 1000
    print(f"        -> {dt * 1000:.2f} ms por imagem a {w}x{h}")
    check("1000 capturas: GDI nao cresce", gdi(), before)
    for i in range(20):  # cada tamanho novo refaz o bitmap
        u.SetWindowPos(tgt, None, 0, 0, 300 + i * 10, 250, SWP)
        s = alvo.capture()
        if s[:2] != client(tgt): break
    check("acompanha o resize", s[:2], client(tgt))
    check("resize: GDI nao cresce", gdi(), before)

    print("[estado da janela]")
    check("client_size = GetClientRect", alvo.client_size, client(tgt))
    u.SetWindowPos(tgt, None, 0, 0, 640, 480, SWP); time.sleep(0.2)
    check("client_size apos resize", alvo.client_size, client(tgt))
    check("client_size = capture", alvo.client_size, alvo.capture()[:2])
    check("is_minimized normal", alvo.is_minimized, False)
    check("exists aberta", alvo.exists, True)

    print("[minimizada e fechada]")
    u.ShowWindow(tgt, 6); time.sleep(0.4)
    check("minimizada: is_minimized", alvo.is_minimized, True)
    check("minimizada: client_size", alvo.client_size, (0, 0))
    check("minimizada: exists", alvo.exists, True)
    check("minimizada: capture None", alvo.capture(), None)
    u.ShowWindow(tgt, 9); time.sleep(0.6)
    check("restaurada: is_minimized", alvo.is_minimized, False)
    check("restaurada: client_size", alvo.client_size, client(tgt))
    s = alvo.capture()
    check("restaurada: volta a capturar", bgr(s, 20, 20), GREEN)
    sem = pk.Input()
    raises("sem alvo: capture", ValueError, sem.capture)
    raises("sem alvo: client_size", ValueError, lambda: sem.client_size)
    check("sem alvo: exists", sem.exists, False)
    proc.terminate(); proc.wait(); time.sleep(0.3)
    check("fechada: exists", alvo.exists, False)
    raises("fechada: capture", RuntimeError, alvo.capture)
    raises("fechada: client_size", RuntimeError, lambda: alvo.client_size)
    raises("fechada: is_minimized", RuntimeError, lambda: alvo.is_minimized)
    del alvo
    check("Input liberado: GDI volta", gdi() <= before, True)
finally:
    proc.kill(); proc.wait()
print(f"\nRESULTADO: {ok} passaram, {fail} falharam")
sys.exit(1 if fail else 0)
