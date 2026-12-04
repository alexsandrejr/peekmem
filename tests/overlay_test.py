"""Teste do overlay (so Windows, precisa de desktop): abre uma janela alvo azul,
desenha por cima e confere os pixels que chegaram na tela."""
import ctypes, os, struct, subprocess, sys, tempfile, time, types, zlib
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

for f in ("CreateCompatibleDC", "CreateCompatibleBitmap", "SelectObject"):
    getattr(g, f).restype = P
g.CreateCompatibleDC.argtypes = [P]
g.CreateCompatibleBitmap.argtypes = [P, ctypes.c_int, ctypes.c_int]
g.SelectObject.argtypes = [P, P]
g.BitBlt.argtypes = [P] + [ctypes.c_int] * 4 + [P, ctypes.c_int, ctypes.c_int, wt.DWORD]
g.GetDIBits.argtypes = [P, P, wt.UINT, wt.UINT, P, P, wt.UINT]
g.DeleteObject.argtypes = [P]
g.DeleteDC.argtypes = [P]
def grab(x0, y0, x1, y1):
    """Captura a regiao de uma vez (GetPixel ponto a ponto e lento); devolve px(x, y) -> 0xRRGGBB."""
    ox, oy = origin()
    w, h = x1 - x0, y1 - y0
    mem = g.CreateCompatibleDC(dc)
    bmp = g.CreateCompatibleBitmap(dc, w, h)
    old = g.SelectObject(mem, bmp)
    g.BitBlt(mem, 0, 0, w, h, dc, ox + x0, oy + y0, 0x00CC0020)  # SRCCOPY
    info = struct.pack("<IiiHHIIiiII", 40, w, -h, 1, 32, 0, 0, 0, 0, 0, 0)  # BITMAPINFOHEADER, de cima para baixo
    hdr = ctypes.create_string_buffer(info, 40 + 12)
    buf = ctypes.create_string_buffer(w * h * 4)
    g.GetDIBits(mem, bmp, 0, h, buf, hdr, 0)
    g.SelectObject(mem, old); g.DeleteObject(bmp); g.DeleteDC(mem)
    raw = buf.raw
    def px(x, y):
        i = ((y - y0) * w + (x - x0)) * 4  # BGRA
        return raw[i + 2] << 16 | raw[i + 1] << 8 | raw[i]
    return px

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
    img = ov.load_image(os.path.join(tmp, "á.png"))
    half = os.path.join(tmp, "b.png")  # sem load_image: image() carrega pelo caminho
    check("load_image: tamanho", (img.width, img.height), (4, 4))
    def frames(n=20):
        for _ in range(n):
            if not ov.frame(): return False
            ov.rect(50, 50, 60, 60, "red", fill=True)
            ov.rect(150, 50, 60, 60, (0, 255, 0), thickness=4)
            ov.line(50, 200, 350, 200, "#FFFF00", 5)
            ov.rect(250, 50, 60, 60, (255, 0, 0, 128), fill=True)  # meio transparente
            ov.text(50, 230, "HP 100", 24)
            ov.image(img, 50, 130, 40, 40)
            ov.image(img, 110, 130)  # tamanho original: 4x4
            ov.image(half, 320, 130, width=40, height=40)
            ov.image(img, 350, 60, 40, 40, opacity=0.5)
            ov.circle(180, 150, 20, 0x00FFFFFF, fill=True)
            ov.circle(280, 150, 20, "cyan", thickness=4)
            ov.text(200, 230, "WWWW", 24, font=FONT)
            ov.rect(10, 270, 20, 20, fill=True)  # sem cor: branco
        ov.end()  # mostra o ultimo quadro antes de conferir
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
    check("cor padrao: branco", hex(pixel(20, 280)), hex(0xFFFFFF))
    check("imagem pelo caminho: cache", ov.load_image(half).path.name, "b.png")
    for name, bad, exc in [("cor nome desconhecido", "vermelhoo", ValueError), ("cor hex curto", "#FFF", ValueError),
                           ("cor tupla 2 itens", (1, 2), ValueError), ("cor fora de 0..255", (300, 0, 0), ValueError),
                           ("cor bool", True, ValueError), ("cor int negativo", -1, ValueError),
                           ("cor de tipo errado", 1.5, TypeError)]:
        try:
            ov.rect(0, 0, 1, 1, bad); check(name, "sem excecao", exc.__name__)
        except exc as e:
            check(name, type(e).__name__, exc.__name__)
    try:
        ov.text(0, 0, "x", align="middle"); check("align invalido", "sem excecao", "ValueError")
    except ValueError as e:
        check("align invalido", "ValueError", "ValueError"); print("        ->", e)
    frames(); time.sleep(0.2)  # redesenha: os erros acima podem ter anotado algo
    for name, fn, exc in [("imagem inexistente", lambda: ov.load_image("nao_existe.png"), RuntimeError),
                          ("arquivo que nao e imagem", lambda: ov.load_image(__file__), RuntimeError),
                          ("imagem de tipo errado", lambda: ov.image(99, 0, 0), TypeError),
                          ("imagem inexistente em image()", lambda: ov.image("nao_existe.png", 0, 0), RuntimeError)]:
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
    TX = (100, 230, 320, 270)  # regiao em volta do texto dos testes abaixo
    def text_frame(**kw):
        """Desenha so o texto e devolve a captura da regiao."""
        for _ in range(10):
            ov.frame(); ov.text(200, 236, "WWWW", 24, font=FONT, **kw)
        ov.end(); time.sleep(0.3)
        return grab(*TX)
    def ink_columns(px):
        cols = [x for x in range(TX[0], TX[2]) if any(ink(px(x, y)) for y in range(TX[1], TX[3]))]
        return (cols[0], cols[-1]) if cols else None
    left = ink_columns(text_frame())
    check("align left: comeca no x", left is not None and abs(left[0] - 200) <= 3, True)
    center = ink_columns(text_frame(align="center"))
    check("align center", center is not None and abs((center[0] + center[1]) / 2 - 200) <= 3, True)
    right_ = ink_columns(text_frame(align="right"))
    check("align right", right_ is not None and abs(right_[1] - 200) <= 3, True)
    def count(px, test):
        return sum(test(px(x, y)) for x in range(TX[0], TX[2]) for y in range(TX[1], TX[3]))
    dark = lambda c: c & 0xFF < 0x40  # azul baixo: preto (ou vermelho) por cima do alvo azul
    check("sem outline: nada escuro", count(text_frame(), dark), 0)
    check("outline=True desenha contorno", count(text_frame(outline=True), dark) > 10, True)
    check("outline com cor", count(text_frame(outline="red"), lambda c: c == 0xFF0000) > 10, True)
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
    ov3 = pk.Overlay(pk.Process(pid.value), foreground_only=False); ov3.begin()
    check("alvo por pk.Process", ov3.size, ov.size)
    del ov3
    # qualquer objeto com .pid (como subprocess.Popen; o Popen em si nao serve aqui porque,
    # num venv, o python.exe e um lancador e a janela e do processo filho)
    ov4 = pk.Overlay(types.SimpleNamespace(pid=pid.value), foreground_only=False); ov4.begin()
    check("alvo por objeto com .pid", ov4.size, ov.size)
    del ov4
    exe = os.path.basename(sys.executable)  # o alvo roda no mesmo python.exe; o teste em si nao tem janela
    try:
        pk.Overlay(exe, foreground_only=False).begin(); check("alvo por nome do .exe", "ok", "ok")
    except RuntimeError as e:
        check("alvo por nome do .exe", str(e), "ok")
    ov5 = pk.Overlay(hwnd=tgt, foreground_only=False); ov5.begin()
    check("alvo por hwnd", ov5.size, ov.size)
    del ov5
    try:
        pk.Overlay(TITLE, hwnd=tgt); check("target e hwnd juntos", "sem excecao", "ValueError")
    except ValueError:
        check("target e hwnd juntos", "ValueError", "ValueError")
    try:
        pk.Overlay("nao_existe_xyz.exe"); check("exe inexistente", "sem excecao", "RuntimeError")
    except RuntimeError as e:
        check("exe inexistente", "not found" in str(e), True); print("        ->", e)
    # world_to_screen do overlay usa ov.size; a identidade leva (0, 0, 0.5) ao centro
    I = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]
    wx, wy = ov.world_to_screen(I, (0, 0, 0.5))
    check("world_to_screen do overlay", (wx, wy), (ov.size[0] / 2, ov.size[1] / 2))
    check("world_to_screen = funcao solta", ov.world_to_screen(I, (0.5, 0.5, 0)), pk.world_to_screen(I, (0.5, 0.5, 0), *ov.size))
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
    while ov.frame():  # o quadro em que sai com break nao e desenhado
        n += 1
        ov.rect(50, 50, 60, 60, "lime", fill=True)
        if n == 5: break
    time.sleep(0.2)
    check("frame() desenha", hex(pixel(80, 80)), hex(0x00FF00))
    check("frames() saiu", hasattr(ov, "frames"), False)
    u.ShowWindow(tgt, 6); time.sleep(0.5)
    check("minimizado: begin True", frames(3), True)
    check("minimizado: escondido", bool(u.IsWindowVisible(hov)), False)
    u.ShowWindow(tgt, 9); time.sleep(0.6); frames()
    check("restaurado: visivel", bool(u.IsWindowVisible(hov)), True)
    proc.terminate(); proc.wait(); time.sleep(0.3)
    check("alvo fechou: begin False", ov.begin(), False)
    check("alvo fechou: frame() False", ov.frame(), False)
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
