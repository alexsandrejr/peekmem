"""Teste do overlay (so Windows, precisa de desktop): abre uma janela alvo azul,
desenha por cima e confere os pixels que chegaram na tela."""
import ctypes, subprocess, sys, time
from ctypes import wintypes as wt
import peekmem as pk

TITLE = "peekmem overlay target"
TARGET = f"""
import ctypes
ctypes.windll.user32.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))
import tkinter as tk
r = tk.Tk(); r.title({TITLE!r}); r.geometry('400x300+200+200'); r.configure(bg='#0000ff')
r.attributes('-topmost', True)
r.mainloop()
"""
P = ctypes.c_void_p
u, g = ctypes.windll.user32, ctypes.windll.gdi32
u.SetThreadDpiAwarenessContext.restype = P
u.SetThreadDpiAwarenessContext.argtypes = [P]
u.SetThreadDpiAwarenessContext(-4)
for f in ("FindWindowW", "GetForegroundWindow", "WindowFromPoint", "GetAncestor", "GetDC"):
    getattr(u, f).restype = P
u.FindWindowW.argtypes = [wt.LPCWSTR, wt.LPCWSTR]
u.WindowFromPoint.argtypes = [wt.POINT]
u.GetAncestor.argtypes = [P, wt.UINT]
u.GetWindowLongW.argtypes = [P, ctypes.c_int]
u.ClientToScreen.argtypes = [P, P]
u.GetClientRect.argtypes = [P, P]
u.GetDC.argtypes = [P]
u.IsWindowVisible.argtypes = [P]
u.ShowWindow.argtypes = [P, ctypes.c_int]
u.SetWindowPos.argtypes = [P, P] + [ctypes.c_int] * 4 + [wt.UINT]
g.GetPixel.argtypes = [P, ctypes.c_int, ctypes.c_int]

ok = fail = 0
def check(name, got, want):
    global ok, fail
    good = got == want
    ok, fail = ok + good, fail + (not good)
    print(f"  {'PASS' if good else 'FAIL'}  {name:<28} got={got!r} want={want!r}")

dc = u.GetDC(None)
def origin():
    p = wt.POINT(0, 0)
    u.ClientToScreen(tgt, ctypes.byref(p))
    return p.x, p.y
def pixel(x, y):
    ox, oy = origin()
    c = g.GetPixel(dc, ox + x, oy + y) & 0xFFFFFF  # 0xBBGGRR
    return (c & 0xFF) << 16 | (c & 0xFF00) | c >> 16

proc = subprocess.Popen([sys.executable, "-c", TARGET])
try:
    for _ in range(100):
        tgt = u.FindWindowW(None, TITLE)
        if tgt: break
        time.sleep(0.05)
    time.sleep(0.7)
    fg = u.GetForegroundWindow()
    ov = pk.Overlay(TITLE)
    check("foco nao roubado", u.GetForegroundWindow(), fg)

    def frames(n=20):
        for _ in range(n):
            if not ov.begin(): return False
            ov.rect(50, 50, 60, 60, 0xFF0000FF, fill=True)
            ov.rect(150, 50, 60, 60, 0x00FF00FF, thickness=4)
            ov.line(50, 200, 350, 200, 0xFFFF00FF, 5)
            ov.rect(250, 50, 60, 60, 0xFF000080, fill=True)  # meio transparente
            ov.text(50, 230, "HP 100", 24)
            ov.end()
        return True
    check("begin com alvo vivo", frames(), True)
    time.sleep(0.2)
    check("rect cheio", hex(pixel(80, 80)), hex(0xFF0000))
    check("rect contorno", hex(pixel(150, 80)), hex(0x00FF00))
    check("dentro do contorno", hex(pixel(180, 80)), hex(0x0000FF))
    check("linha", hex(pixel(200, 200)), hex(0xFFFF00))
    check("fundo transparente", hex(pixel(20, 20)), hex(0x0000FF))
    c = pixel(280, 80)
    check("alpha 50%", abs((c >> 16) - 128) < 4 and abs((c & 255) - 127) < 4, True)
    check("texto desenhado", any(pixel(x, y) != 0x0000FF for x in range(50, 130) for y in range(238, 258, 4)), True)

    hov = u.FindWindowW("peekmem_overlay", None)
    ex = u.GetWindowLongW(hov, -20)
    check("fora da barra (TOOLWINDOW)", bool(ex & 0x80) and not ex & 0x40000, True)
    check("nao ativa (NOACTIVATE)", bool(ex & 0x08000000), True)
    ox, oy = origin()
    under = u.GetAncestor(u.WindowFromPoint(wt.POINT(ox + 80, oy + 80)), 2)
    check("clique atravessa", under, u.GetAncestor(tgt, 2))

    u.SetWindowPos(tgt, None, 300, 260, 0, 0, 0x0001 | 0x0004 | 0x0010)  # so move
    time.sleep(0.3); frames(); time.sleep(0.2)
    check("segue o alvo", hex(pixel(80, 80)), hex(0xFF0000))
    u.SetWindowPos(tgt, None, 0, 0, 600, 420, 0x0002 | 0x0004 | 0x0010)  # so tamanho
    time.sleep(0.3); frames(); time.sleep(0.2)
    rc = wt.RECT()
    u.GetClientRect(tgt, ctypes.byref(rc))
    check("segue o tamanho", ov.size, (rc.right, rc.bottom))
    check("pixel apos resize", hex(pixel(80, 80)), hex(0xFF0000))
    u.ShowWindow(tgt, 6); time.sleep(0.5)
    check("minimizado: begin True", frames(3), True)
    check("minimizado: escondido", bool(u.IsWindowVisible(hov)), False)
    u.ShowWindow(tgt, 9); time.sleep(0.6); frames()
    check("restaurado: visivel", bool(u.IsWindowVisible(hov)), True)
    proc.terminate(); proc.wait(); time.sleep(0.3)
    check("alvo fechou: begin False", ov.begin(), False)
    del ov
    check("janela destruida", u.FindWindowW("peekmem_overlay", None), None)
    try:
        pk.Overlay("nao_existe_xyz")
        check("titulo inexistente", "sem excecao", "RuntimeError")
    except RuntimeError as e:
        check("titulo inexistente", "RuntimeError", "RuntimeError")
        print("        ->", e)
finally:
    proc.kill(); proc.wait()
print(f"\nRESULTADO: {ok} passaram, {fail} falharam")
sys.exit(1 if fail else 0)
