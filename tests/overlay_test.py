"""Teste do overlay (so Windows, precisa de desktop): abre uma janela alvo azul,
desenha por cima e confere os pixels que chegaram na tela."""
import ctypes, os, struct, subprocess, sys, tempfile, time, zlib
import tkinter as tk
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

u.GetWindowThreadProcessId.argtypes = [P, P]
u.SetForegroundWindow.argtypes = [P]
u.AttachThreadInput.argtypes = [wt.DWORD, wt.DWORD, wt.BOOL]
ENUM = ctypes.WINFUNCTYPE(wt.BOOL, P, wt.LPARAM)
def all_overlays():
    out = []
    def visit(h, _):
        name = ctypes.create_unicode_buffer(64)
        u.GetClassNameW(P(h), name, 64)
        if name.value == "peekmem_overlay": out.append(h)
        return True
    u.EnumWindows(ENUM(visit), 0)
    return out
def focus(h):
    """Da o foco a `h`: so quem tem o foco pode passar, entao anexa a thread dele."""
    cur = ctypes.windll.kernel32.GetCurrentThreadId()
    owner = u.GetWindowThreadProcessId(u.GetForegroundWindow(), None)
    u.AttachThreadInput(cur, owner, True)
    u.SetForegroundWindow(h)
    u.AttachThreadInput(cur, owner, False)
    time.sleep(0.1)
    if u.GetForegroundWindow() != h:  # negado: restaurar uma janela costuma ativa-la
        u.ShowWindow(h, 6)
        u.ShowWindow(h, 9)

def png(path, rgba):
    """PNG 4x4 de uma cor so."""
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    raw = (b"\0" + bytes(rgba) * 4) * 4
    with open(path, "wb") as fh:
        fh.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 4, 4, 8, 6, 0, 0, 0))
                 + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))

proc = subprocess.Popen([sys.executable, "-c", TARGET])
try:
    for _ in range(100):
        tgt = u.FindWindowW(None, TITLE)
        if tgt: break
        time.sleep(0.05)
    time.sleep(0.7)
    fg = u.GetForegroundWindow()
    ov = pk.Overlay(TITLE, foreground_only=False)
    check("foco nao roubado", u.GetForegroundWindow(), fg)

    FONT = "Segoe UI"
    tmp = tempfile.mkdtemp()
    png(os.path.join(tmp, "á.png"), (255, 0, 255, 255))
    png(os.path.join(tmp, "b.png"), (255, 0, 0, 128))
    img, half = (ov.load_image(os.path.join(tmp, n)) for n in ("á.png", "b.png"))
    def frames(n=20):
        for _ in range(n):
            if not ov.begin(): return False
            ov.rect(50, 50, 60, 60, 0xFF0000FF, fill=True)
            ov.rect(150, 50, 60, 60, 0x00FF00FF, thickness=4)
            ov.line(50, 200, 350, 200, 0xFFFF00FF, 5)
            ov.rect(250, 50, 60, 60, 0xFF000080, fill=True)  # meio transparente
            ov.text(50, 230, "HP 100", 24)
            ov.image(img, 50, 130, 40, 40)
            ov.image(img, 110, 130)  # tamanho original: 4x4
            ov.image(half, 320, 130, 40, 40)
            ov.image(img, 350, 60, 40, 40, opacity=0.5)
            ov.circle(180, 150, 20, 0x00FFFFFF, fill=True)
            ov.circle(280, 150, 20, 0x00FFFFFF, thickness=4)
            ov.text(200, 230, "WWWW", 24, font=FONT)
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

    check("imagem", hex(pixel(70, 150)), hex(0xFF00FF))
    check("imagem tamanho original", (hex(pixel(112, 132)), hex(pixel(116, 136))), (hex(0xFF00FF), hex(0x0000FF)))
    c = pixel(340, 150)
    check("imagem com alpha", abs((c >> 16) - 128) < 4 and abs((c & 255) - 127) < 4, True)
    c = pixel(370, 80)
    check("imagem com opacity", abs((c >> 16) - 128) < 4 and (c & 255) > 250, True)
    for name, fn, exc in [("imagem inexistente", lambda: ov.load_image("nao_existe.png"), RuntimeError),
                          ("arquivo que nao e imagem", lambda: ov.load_image(__file__), RuntimeError),
                          ("id de imagem invalido", lambda: ov.image(99, 0, 0), ValueError)]:
        try:
            fn(); check(name, "sem excecao", exc.__name__)
        except exc as e:
            check(name, type(e).__name__, exc.__name__); print("        ->", e)
    check("circulo cheio", hex(pixel(180, 150)), hex(0x00FFFF))
    check("circulo contorno", (hex(pixel(260, 150)), hex(pixel(280, 150))), (hex(0x00FFFF), hex(0x0000FF)))
    grid = lambda: [pixel(x, y) != 0x0000FF for x in range(200, 300, 3) for y in range(234, 260, 3)]
    a = grid(); FONT = "Consolas"; frames(); time.sleep(0.2); b = grid()
    check("fonte muda o texto", any(a) and any(b) and a != b, True)
    tw, th = ov.text_size("WWWW", 24, FONT)
    wide = ov.text_size("WWWWWWWW", 24, FONT)[0]
    check("text_size cresce com o texto", abs(wide - 2 * tw) < 1 and th > 20, True)
    check("text_size cresce com a fonte", ov.text_size("WWWW", 48, FONT)[0] > 1.8 * tw, True)
    check("text_size espaco no fim", ov.text_size("W ", 24, FONT)[0] > ov.text_size("W", 24, FONT)[0], True)
    def ink(c):  # branco misturado com o azul do alvo; ignora o que passar por cima
        return c & 0xFF == 0xFF and c >> 16 == (c >> 8) & 0xFF and c >> 16 > 0
    column = lambda x: any(ink(pixel(x, y)) for y in range(232, 264))
    right = 200 + round(tw)
    check("text_size bate com a tela", (any(column(x) for x in range(right - 8, right)), any(column(x) for x in range(right + 2, right + 10))), (True, False))
    try:
        ov.text_size("x", 0); check("text_size invalido", "sem excecao", "ValueError")
    except ValueError:
        check("text_size invalido", "ValueError", "ValueError")
    for size in (0, -1, float("nan"), float("inf")):
        try:
            ov.text(0, 0, "x", size); check("tamanho invalido", "sem excecao", "ValueError")
        except ValueError:
            check(f"tamanho invalido {size}", "ValueError", "ValueError")

    hov = u.FindWindowW("peekmem_overlay", None)
    ex = u.GetWindowLongW(hov, -20)
    check("fora da barra (TOOLWINDOW)", bool(ex & 0x80) and not ex & 0x40000, True)
    check("nao ativa (NOACTIVATE)", bool(ex & 0x08000000), True)
    ox, oy = origin()
    under = u.GetAncestor(u.WindowFromPoint(wt.POINT(ox + 80, oy + 80)), 2)
    check("clique atravessa", under, u.GetAncestor(tgt, 2))

    ovp = pk.Overlay("OVERLAY target", foreground_only=False, partial=True); ovp.begin()
    check("titulo parcial", ovp.size, ov.size)
    del ovp
    try:
        pk.Overlay("nada_assim_xyz", partial=True); check("parcial inexistente", "sem excecao", "RuntimeError")
    except RuntimeError as e:
        check("parcial inexistente", "RuntimeError", "RuntimeError"); print("        ->", e)
    pid = wt.DWORD()
    u.GetWindowThreadProcessId(tgt, ctypes.byref(pid))
    ov2 = pk.Overlay(pid.value, foreground_only=False); ov2.begin()
    check("alvo por PID", ov2.size, ov.size)
    del ov2
    try:
        pk.Overlay(999999); check("PID sem janela", "sem excecao", "RuntimeError")
    except RuntimeError as e:
        check("PID sem janela", "RuntimeError", "RuntimeError"); print("        ->", e)

    # so em primeiro plano: alterna o foco entre o alvo e outra janela nossa
    mine = tk.Tk(); mine.title("peekmem outra janela"); mine.geometry("200x100+900+200")
    mine.update(); time.sleep(0.3)
    other = u.FindWindowW(None, "peekmem outra janela")
    try:  # alvo e "outra janela" contem "peekmem o"
        pk.Overlay("peekmem o", partial=True); check("parcial ambiguo", "sem excecao", "RuntimeError")
    except RuntimeError as e:
        check("parcial ambiguo", "matches" in str(e), True)
    ovf = pk.Overlay(TITLE)
    hovf = None
    for h in all_overlays():
        if h != hov: hovf = h
    seen = {}
    for w in (other, tgt, other, tgt):
        focus(w); mine.update(); time.sleep(0.4); mine.update()
        ovf.begin(); ovf.end()
        fg = u.GetForegroundWindow()
        seen.setdefault(fg == tgt, []).append(bool(u.IsWindowVisible(hovf)))
    # o Windows pode negar a troca de foco (ex: alguem usando o PC)
    for state, name in ((True, "foco: aparece no alvo"), (False, "foco: some fora do alvo")):
        if state in seen: check(name, seen[state], [state] * len(seen[state]))
        else: print(f"  SKIP  {name}: o Windows negou a troca de foco")
    del ovf
    mine.destroy()

    u.SetWindowPos(tgt, None, 300, 260, 0, 0, 0x0001 | 0x0004 | 0x0010)  # so move
    time.sleep(0.3); frames(); time.sleep(0.2)
    check("segue o alvo", hex(pixel(80, 80)), hex(0xFF0000))
    u.SetWindowPos(tgt, None, 0, 0, 600, 420, 0x0002 | 0x0004 | 0x0010)  # so tamanho
    time.sleep(0.3); frames(); time.sleep(0.2)
    rc = wt.RECT()
    u.GetClientRect(tgt, ctypes.byref(rc))
    check("segue o tamanho", ov.size, (rc.right, rc.bottom))
    check("pixel apos resize", hex(pixel(80, 80)), hex(0xFF0000))
    n = 0
    for f in ov.frames():  # o quadro em que sai do for nao e desenhado
        n += 1
        if n == 1: check("frames() devolve o overlay", f is ov, True)
        f.rect(50, 50, 60, 60, 0x00FF00FF, fill=True)
        if n == 5: break
    del f  # a variavel do for tambem segura o overlay
    time.sleep(0.2)
    check("frames() desenha", hex(pixel(80, 80)), hex(0x00FF00))
    u.ShowWindow(tgt, 6); time.sleep(0.5)
    check("minimizado: begin True", frames(3), True)
    check("minimizado: escondido", bool(u.IsWindowVisible(hov)), False)
    u.ShowWindow(tgt, 9); time.sleep(0.6); frames()
    check("restaurado: visivel", bool(u.IsWindowVisible(hov)), True)
    proc.terminate(); proc.wait(); time.sleep(0.3)
    check("alvo fechou: begin False", ov.begin(), False)
    check("alvo fechou: frames() vazio", list(ov.frames()), [])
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
