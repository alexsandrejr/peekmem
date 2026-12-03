"""Teste de teclado e mouse (precisa de desktop): abre uma janela que anota cada
mensagem recebida e confere o que chegou por cada metodo.

Durante o teste o cursor se mexe e a janela alvo toma o foco."""
import ctypes, subprocess, sys, threading, time
from ctypes import wintypes as wt
import warnings
import peekmem as pk
# nome antigo esquecido no teste vira erro (os antigos sao testados no fim)
warnings.simplefilter("error", DeprecationWarning)

TITLE = "peekmem input target"
TARGET = r"""
import ctypes, sys
from ctypes import wintypes as wt
u, k = ctypes.windll.user32, ctypes.windll.kernel32
P = ctypes.c_void_p
u.SetProcessDpiAwarenessContext(P(-4))
PROC = ctypes.WINFUNCTYPE(ctypes.c_ssize_t, P, wt.UINT, ctypes.c_size_t, ctypes.c_ssize_t)
u.DefWindowProcW.argtypes = [P, wt.UINT, ctypes.c_size_t, ctypes.c_ssize_t]
u.DefWindowProcW.restype = ctypes.c_ssize_t
u.CreateWindowExW.restype = P
u.CreateWindowExW.argtypes = [wt.DWORD, wt.LPCWSTR, wt.LPCWSTR, wt.DWORD] + [ctypes.c_int] * 4 + [P] * 4
u.SetFocus.argtypes = [P]
u.GetRawInputData.argtypes = [P, wt.UINT, P, P, wt.UINT]
k.GetModuleHandleW.restype = P
u.GetKeyState.restype = ctypes.c_short
class WC(ctypes.Structure):
    _fields_ = [("style", wt.UINT), ("proc", PROC), ("a", ctypes.c_int), ("b", ctypes.c_int), ("inst", P),
                ("icon", P), ("cursor", P), ("bg", P), ("menu", wt.LPCWSTR), ("name", wt.LPCWSTR)]
class RID(ctypes.Structure):
    _fields_ = [("page", wt.USHORT), ("usage", wt.USHORT), ("flags", wt.DWORD), ("hwnd", P)]
def say(*a):
    print(*a, flush=True)
def proc(h, m, w, l):
    who = "main" if h == main else "child"
    if m in (0x100, 0x101, 0x104, 0x105):
        say(who, hex(m), w, l & 0xFFFFFFFF, int(u.GetKeyState(0x10) < 0), int(u.GetKeyState(0x11) < 0))
        if m in (0x104, 0x105): return 0    # sem menu de sistema
    elif m in (0x102, 0x106) or 0x200 <= m <= 0x20E or m in (0x06, 0x07, 0x1C):
        say(who, hex(m), w, l & 0xFFFFFFFF)
    elif m == 0xFF:
        buf, n = ctypes.create_string_buffer(64), wt.UINT(64)
        u.GetRawInputData(l, 0x10000003, buf, ctypes.byref(n), 24)
        scan, flags = (int.from_bytes(buf.raw[i:i + 2], "little") for i in (24, 26))
        say("raw", scan, flags)
    elif m == 0x8001:
        u.SetFocus(P({0: main, 1: child, 2: edit}[w])); return 0
    elif m == 0x8002:
        say("sync", w); return 0
    elif m == 0x10:
        u.PostQuitMessage(0); return 0
    return u.DefWindowProcW(h, m, w, l)
main = child = edit = None
cb, inst = PROC(proc), k.GetModuleHandleW(None)
wc = WC(8, cb, 0, 0, inst, None, None, None, None, "peekmem_input_target")
u.RegisterClassW(ctypes.byref(wc))
main = u.CreateWindowExW(8, wc.name, "peekmem input target", 0x10CF0000 | 0x02000000, 200, 200, 500, 400, None, None, inst, None)
child = u.CreateWindowExW(0, wc.name, "filha", 0x50000000, 250, 100, 150, 150, main, None, inst, None)
edit = u.CreateWindowExW(0, "EDIT", "", 0x50000004, 10, 260, 300, 60, main, None, inst, None)
u.SetFocus(main)
u.RegisterRawInputDevices(ctypes.byref(RID(1, 6, 0, main)), 1, ctypes.sizeof(RID))
say("ready", main, child, edit, k.GetCurrentProcessId())
msg = wt.MSG()
while u.GetMessageW(ctypes.byref(msg), None, 0, 0) > 0:
    u.TranslateMessage(ctypes.byref(msg))
    u.DispatchMessageW(ctypes.byref(msg))
"""
P = ctypes.c_void_p
u = ctypes.windll.user32
u.SetThreadDpiAwarenessContext.argtypes = [P]
u.SetThreadDpiAwarenessContext(-4)
u.GetForegroundWindow.restype = P
for f, a in [("PostMessageW", [P, wt.UINT, ctypes.c_size_t, ctypes.c_ssize_t]),
             ("SendMessageW", [P, wt.UINT, ctypes.c_size_t, P]), ("ClientToScreen", [P, P]),
             ("ShowWindow", [P, ctypes.c_int]), ("IsIconic", [P])]:
    getattr(u, f).argtypes = a

ok = fail = 0
def check(name, got, want):
    global ok, fail
    good = got == want
    ok, fail = ok + good, fail + (not good)
    print(f"  {'PASS' if good else 'FAIL'}  {name:<38} got={got!r}" + ("" if good else f" want={want!r}"))
def raises(name, exc, fn, part=""):
    try:
        fn(); check(name, "sem excecao", exc.__name__)
    except exc as e:
        check(name, part in str(e), True); print("        ->", e)

proc = subprocess.Popen([sys.executable, "-c", TARGET], stdout=subprocess.PIPE, text=True)
lines, synced, token = [], threading.Event(), 0
ready = []
while ready[:1] != ["ready"]: ready = proc.stdout.readline().split()
main, child, edit, pid = map(int, ready[1:])  # o pid do Popen pode ser o do launcher do venv
def reader():
    for line in proc.stdout:
        p = line.split()
        if p[0] == "sync":
            if int(p[1]) == token: synced.set()
        else:
            lines.append(p)
threading.Thread(target=reader, daemon=True).start()

def got(fn, *skip):
    """Roda `fn` e devolve o que a janela recebeu (sem as mensagens em `skip`)."""
    global token
    lines.clear(); synced.clear(); token += 1
    fn()
    time.sleep(0.05)
    u.PostMessageW(main, 0x8002, token, 0)
    if not synced.wait(3): raise SystemExit("o alvo nao respondeu")
    return [l for l in lines if l[1] not in skip]
def keys(rows): return [(int(r[1], 16), int(r[2])) for r in rows if r[0] != "raw" and 0x100 <= int(r[1], 16) <= 0x105]
def caps(): return u.GetKeyState(0x14) & 1
def typed(c): return ord(c.swapcase() if caps() else c)  # o que a tecla escreve agora
def focus(n): u.SendMessageW(main, 0x8001, n, None)
def edit_text():
    buf = ctypes.create_unicode_buffer(256)
    u.SendMessageW(edit, 0x0D, 256, ctypes.cast(buf, P))
    return buf.value
def xy(l): return (int(l) & 0xFFFF, int(l) >> 16)

KD, KU, CH, SD, SU = 0x100, 0x101, 0x102, 0x104, 0x105
MOVE, LD, LU, LDBL, RD, RU = 0x200, 0x201, 0x202, 0x203, 0x204, 0x205
try:
    time.sleep(0.5)
    print("— janelas —")
    inp = pk.Input(TITLE)
    check("alvo por titulo", inp.hwnd, main)
    check("alvo por PID", pk.Input(pid).hwnd, main)
    check("titulo parcial", pk.Input("INPUT target", partial=True).hwnd, main)
    check("alvo por hwnd", pk.Input(hwnd=child).hwnd, child)
    check("list_windows", [w for w in pk.list_windows() if w[0] == main], [(main, pid, "peekmem_input_target", TITLE)])
    check("list_windows(filhas)", {(w[0], w[2]) for w in pk.list_windows(main)}, {(child, "peekmem_input_target"), (edit, "Edit")})

    print("— teclado: post —")
    focus(0)
    rows = [r for r in got(lambda: inp.keyboard.press("a"))]
    check("a", keys(rows), [(KD, 65), (CH, typed("a")), (KU, 65)])
    check("a: lParam", [int(r[3]) for r in rows if r[1] in ("0x100", "0x101")], [0x001E0001, 0xC01E0001])
    check("a == A", keys(got(lambda: inp.keyboard.press("A")))[0], (KD, 65))
    rows = got(lambda: inp.keyboard.press("up"))
    check("seta: estendida", [int(r[3]) for r in rows], [0x01480001, 0xC1480001])
    rows = got(lambda: inp.keyboard.press("numpad_up"))
    check("numerico: nao estendida", [int(r[3]) for r in rows], [0x00480001, 0xC0480001])
    check("f1 / f12 / f24", [keys(got(lambda: inp.keyboard.press(k)))[0][1] for k in ("f1", "f12", "f24")], [0x70, 0x7B, 0x87])
    check("codigo virtual", keys(got(lambda: inp.keyboard.press(0x41)))[0], (KD, 65))
    check("scan code", keys(got(lambda: inp.keyboard.press("sc:1e")))[0], (KD, 65))
    check("scan code estendido", int(got(lambda: inp.keyboard.press("sc:e048"))[0][3]), 0x01480001)
    check("ctrl+shift+f5", keys(got(lambda: inp.keyboard.press("ctrl+shift+f5"))),
          [(KD, 17), (KD, 16), (KD, 116), (KU, 116), (KU, 16), (KU, 17)])
    check("alt+f5: tecla de sistema", keys(got(lambda: inp.keyboard.press("alt+f5"))), [(SD, 18), (SD, 116), (SU, 116), (KU, 18)])
    check("alt+f5: bit 29", bool(int(got(lambda: inp.keyboard.press("alt+f5"))[1][3]) & 1 << 29), True)
    check("alt sozinho", keys(got(lambda: inp.keyboard.press("alt"))), [(SD, 18), (SU, 18)])
    check("f10", keys(got(lambda: inp.keyboard.press("f10"))), [(SD, 0x79), (SU, 0x79)])
    rows = got(lambda: (inp.keyboard.down("f5"), inp.keyboard.down("f5"), inp.keyboard.up("f5")))
    check("repeticao: bit 30", [int(r[3]) >> 30 for r in rows], [0, 1, 3])
    t = time.perf_counter(); inp.keyboard.press("f5", hold_time=0.2); t = time.perf_counter() - t; got(lambda: None)
    check("hold", 0.19 < t < 0.4, True)
    rows = got(lambda: inp.keyboard.write("Aé€😀"))
    check("write: caracteres", [r[2] for r in rows], [str(v) for v in (65, 0xE9, 0x20AC, 0xD83D, 0xDE00)])
    check("write: enter", [r[2] for r in got(lambda: inp.keyboard.write("a\r\nb\tc"))], ["97", "13", "98", "9", "99"])

    t = time.perf_counter(); rows = got(lambda: inp.keyboard.press("ctrl+shift+f5", hold_time=0, gap=0.1)); t = time.perf_counter() - t
    check("gap: mesma ordem", keys(rows), [(KD, 17), (KD, 16), (KD, 116), (KU, 116), (KU, 16), (KU, 17)])
    check("gap: 4 pausas", 0.39 < t < 0.8, True)

    print("— segurar —")
    def holding():
        with inp.keyboard.hold("ctrl+shift") as same:
            same.press("f5")
    check("hold", keys(got(holding)), [(KD, 17), (KD, 16), (KD, 116), (KU, 116), (KU, 16), (KU, 17)])
    def hold_click():
        with inp.keyboard.hold("shift"): inp.mouse.click(100, 50)
    check("hold + clique: MK_SHIFT", [int(r[2]) for r in got(hold_click) if r[1] == "0x201"], [5])
    def hold_error():
        try:
            with inp.keyboard.hold("shift"): raise KeyError("x")
        except KeyError: pass
    check("hold: solta no erro", keys(got(hold_error)), [(KD, 16), (KU, 16)])
    h = inp.keyboard.hold("f5")
    def nested():
        with h:
            with h: pass
            inp.keyboard.press("f6")
    check("hold aninhado", keys(got(nested)), [(KD, 116), (KD, 117), (KU, 117), (KU, 116)])
    def hold_kept():
        inp.keyboard.down("shift")
        with inp.keyboard.hold("shift"): pass
        inp.keyboard.press("f5"); inp.keyboard.up("shift")
    check("hold: nao solta o que ja estava", keys(got(hold_kept)), [(KD, 16), (KD, 116), (KU, 116), (KU, 16)])
    def hold_released():
        with inp.keyboard.hold("f5"): inp.release_all()
    check("hold + release_all", keys(got(hold_released)), [(KD, 116), (KU, 116)])

    print("— sequencia e repeticao —")
    t = time.perf_counter()
    rows = got(lambda: inp.sequence(["f5", 0.2, ("mouse.click", 100, 50), ("keyboard.write", "x"), ("keyboard.press", 0x75, 0)]), "0x200")
    t = time.perf_counter() - t
    check("sequence", [(int(r[1], 16), int(r[2])) for r in rows],
          [(KD, 116), (KU, 116), (LD, 1), (LU, 0), (CH, 120), (KD, 117), (KU, 117)])
    check("sequence: pausa", t > 0.2, True)
    check("sequence: method", keys(got(lambda: inp.sequence(["f5"], method="message"))), [(KD, 116), (KU, 116)])
    check("sequence vazia", got(lambda: inp.sequence([])), [])
    def broken():
        inp.keyboard.down("f7")
        try: inp.sequence([("keyboard.down", "shift"), ("mouse.down", 100, 50), ("mouse.click", 1)])
        except ValueError: pass
    rows = got(broken, "0x200")
    check("sequence: erro solta o que e dela", [(int(r[1], 16), int(r[2])) for r in rows],
          [(KD, 0x76), (KD, 16), (LD, 5), (LU, 4), (KU, 16)])
    got(lambda: inp.keyboard.up("f7"))
    def typo():
        try: inp.sequence(["f5", "nada"])
        except ValueError: pass
    check("sequence: confere antes de comecar", got(typo), [])
    n = []
    rows = got(lambda: n.append(inp.repeat("f5", times=3, interval=0.01)))
    check("repeat", (n, keys(rows)), ([3], [(KD, 116), (KU, 116)] * 3))
    rows = got(lambda: inp.repeat(["f5", ("keyboard.press", "f6")], times=2, interval=0))
    check("repeat: lista", [v for m, v in keys(rows) if m == KD], [116, 117] * 2)
    check("repeat 0 vezes", (inp.repeat("f5", times=0), got(lambda: None)), (0, []))
    check("keyboard.wait: tempo", pk.keyboard.wait("f24", timeout=0.1), False)

    print("— teclado: message / attach —")
    check("message", keys(got(lambda: inp.keyboard.press("f5", method="message"))), [(KD, 116), (KU, 116)])
    check("message: write", keys(got(lambda: inp.keyboard.write("x", method="message"))), [(CH, 120)])
    rows = got(lambda: inp.keyboard.press("shift+a", method="post"))
    check("post: GetKeyState nao ve o shift", (rows[1][4], (CH, typed("a")) in keys(rows)), ("0", True))
    rows = got(lambda: inp.keyboard.press("shift+a", method="attach"))
    check("attach: GetKeyState ve o shift", [(r[4]) for r in rows if r[1] == "0x100" and r[2] == "65"], ["1"])
    check("attach: escreve com shift", (CH, typed("A")) in keys(rows), True)
    rows = got(lambda: inp.keyboard.press("a", method="attach"))
    check("attach: shift solto depois", (CH, typed("a")) in keys(rows), True)
    rows = got(lambda: inp.keyboard.press("ctrl+f5", method="attach"))
    check("attach: ctrl", [r[5] for r in rows if r[2] == "116" and r[1] == "0x100"], ["1"])

    print("— controles filhos —")
    focus(2)
    inp.keyboard.write("olá "); inp.keyboard.write("mundo") if caps() else inp.keyboard.write("mundo", mode="keys"); got(lambda: None)
    check("campo com foco recebe o texto", edit_text(), "olá mundo")
    inp.keyboard.write("X", mode="replace"); check("replace", edit_text(), "olá mundoX")
    inp.keyboard.write("novo\r\ntexto", mode="settext"); check("settext", edit_text(), "novo\r\ntexto")
    flat = pk.Input(TITLE, child=False)
    check("child=False", got(lambda: flat.keyboard.press("f5"))[0][0], "main")
    focus(1)
    check("filha com foco", {r[0] for r in got(lambda: inp.keyboard.press("f5"))}, {"child"})
    focus(0)

    print("— mouse: post —")
    rows = got(lambda: inp.mouse.click(100, 50))
    check("clique", [(r[0], int(r[1], 16), int(r[2]), xy(r[3])) for r in rows],
          [("main", MOVE, 0, (100, 50)), ("main", LD, 1, (100, 50)), ("main", LU, 0, (100, 50))])
    rows = got(lambda: inp.mouse.click(260, 120))
    check("clique na filha", {(r[0], xy(r[3])) for r in rows}, {("child", (10, 20))})
    check("child=False: coordenadas da janela", {(r[0], xy(r[3])) for r in got(lambda: flat.mouse.click(260, 120))}, {("main", (260, 120))})
    check("direito", [int(r[1], 16) for r in got(lambda: inp.mouse.click(100, 50, "right"))], [MOVE, RD, RU])
    check("meio", [int(r[1], 16) for r in got(lambda: inp.mouse.click(100, 50, "middle"))], [MOVE, 0x207, 0x208])
    rows = got(lambda: inp.mouse.click(100, 50, "x2"))
    check("x2", [(int(r[1], 16), int(r[2])) for r in rows], [(MOVE, 0), (0x20B, 0x20040), (0x20C, 0x20000)])
    check("duplo clique", [int(r[1], 16) for r in got(lambda: inp.mouse.click(100, 50, count=2))], [MOVE, LD, LU, LDBL, LU])
    check("sem x e y: ultima posicao", {xy(r[3]) for r in got(lambda: inp.mouse.click())}, {(100, 50)})
    def ctrl_click():
        inp.keyboard.down("ctrl"); inp.mouse.click(100, 50); inp.keyboard.up("ctrl")
    check("ctrl+clique: MK_CONTROL", [int(r[2]) for r in got(ctrl_click) if r[1] == "0x201"], [9])
    rows = got(lambda: inp.mouse.drag((100, 50), (300, 150), duration=0.1))
    check("arrasto: pontas", (int(rows[1][1], 16), xy(rows[1][3]), int(rows[-1][1], 16), xy(rows[-1][3])), (LD, (100, 50), LU, (300, 150)))
    check("arrasto: caminho com o botao", (len(rows) > 8, {r[2] for r in rows[2:-1]}, {r[0] for r in rows}), (True, {"1"}, {"main"}))
    path = [(20, 20), (120, 20), (120, 90), (30, 60)]
    rows = got(lambda: inp.mouse.drag_path(path, duration=0.3))
    seen = [xy(r[3]) for r in rows]
    check("drag_path: passa pelos pontos", [p for p in seen if p in path][2:-1], path[1:])
    check("drag_path: um apertar e um soltar", [int(r[1], 16) for r in rows if r[1] != "0x200"], [LD, LU])
    check("drag_path: com o botao", {r[2] for r in rows[2:-1]}, {"1"})
    rows = got(lambda: inp.mouse.scroll(-2, 100, 50), "0x200")
    p = wt.POINT(100, 50); u.ClientToScreen(main, ctypes.byref(p))
    check("roda", (int(rows[0][1], 16), ctypes.c_short(int(rows[0][2]) >> 16).value, xy(rows[0][3])), (0x20A, -240, (p.x, p.y)))
    check("roda horizontal", int(got(lambda: inp.mouse.scroll(1, 100, 50, horizontal=True), "0x200")[0][1], 16), 0x20E)
    check("message: clique", [int(r[1], 16) for r in got(lambda: inp.mouse.click(100, 50, method="message"))], [MOVE, LD, LU])
    before = pk.mouse.position
    inp.mouse.move(10, 10)
    check("cursor real nao se moveu", pk.mouse.position, before)

    print("— mouse e teclado (0.8.0) —")
    check("mesmo objeto", (inp.mouse is inp.mouse, inp.keyboard is inp.keyboard), (True, True))
    check("repr", (repr(pk.mouse), repr(pk.keyboard)), ("<peekmem.Mouse (whole screen)>", "<peekmem.Keyboard (whole system)>"))
    was = pk.mouse.position
    p = wt.POINT(30, 40); u.ClientToScreen(main, ctypes.byref(p))
    u.SetCursorPos(p.x, p.y)
    check("mouse.position no alvo", inp.mouse.position, (30, 40))
    check("pk.mouse.position na tela", pk.mouse.position, (p.x, p.y))
    u.SetCursorPos(*was); got(lambda: None)
    check("mouse.is_pressed", inp.mouse.is_pressed("x2"), False)
    check("mouse.wait: tempo", pk.mouse.wait("x2", timeout=0.05), False)
    check("keyboard.is_pressed", inp.keyboard.is_pressed("f24"), False)
    rows = got(lambda: inp.sequence(["f5", lambda: inp.keyboard.press("f6")]))
    check("sequence: funcao", [v for m, v in keys(rows) if m == KD], [116, 117])
    def broken_func():
        try: inp.sequence([("keyboard.down", "shift"), lambda: 1 / 0])
        except ZeroDivisionError: pass
    check("sequence: funcao com erro solta", keys(got(broken_func)), [(KD, 16), (KU, 16)])
    def hold_as():
        with inp.keyboard.hold("f5") as kb:
            kb.press("f6")
            return kb is inp.keyboard
    same = []
    check("hold devolve o teclado", (keys(got(lambda: same.append(hold_as()))), same),
          ([(KD, 116), (KD, 117), (KU, 117), (KU, 116)], [True]))

    print("— soltar —")
    with pk.Input(TITLE) as tmp:
        got(lambda: (tmp.keyboard.down("f5"), tmp.mouse.down(100, 50)))
        rows = got(lambda: tmp.__exit__(None, None, None))
    check("with solta tudo", [int(r[1], 16) for r in rows], [LU, KU])
    tmp = pk.Input(TITLE); got(lambda: tmp.keyboard.down("f6"))
    def drop():
        global tmp
        del tmp
    check("Input descartado solta", keys(got(drop)), [(KU, 0x75)])
    code = f"import peekmem as pk, sys; i = pk.Input(hwnd={main}); sys.keep = [i]; sys.keep.append(sys.keep); i.keyboard.down('f7')"
    check("fim do Python solta", keys(got(lambda: subprocess.run([sys.executable, "-c", code], check=True))), [(KD, 0x76), (KU, 0x76)])

    print("— threads —")
    def worker(k):
        for _ in range(5): inp.keyboard.press(k, hold_time=0.01)
    ts = [threading.Thread(target=worker, args=(k,)) for k in ("ctrl+f5", "shift+f6")]
    rows = keys(got(lambda: ([t.start() for t in ts], [t.join() for t in ts])))
    groups = [tuple(r[1] for r in rows[i:i + 4]) for i in range(0, len(rows), 4)]
    check("combos inteiros", sorted(set(groups)), [(16, 0x75, 0x75, 16), (17, 0x74, 0x74, 17)])

    print("— foco —")
    rows = got(inp.fake_focus)
    check("fake_focus", [int(r[1], 16) for r in rows], [0x1C, 0x06, 0x07])
    real = pk.Input(TITLE, "send")
    try:
        u.ShowWindow(main, 6); time.sleep(0.4)
        check("minimizado: post funciona", keys(got(lambda: inp.keyboard.press("f5"))), [(KD, 116), (KU, 116)])
        raises("minimizado: clique real recusado", RuntimeError, lambda: real.mouse.click(100, 50), "minimized")
        raises("sem foco: tecla real recusada", RuntimeError, lambda: real.keyboard.press("f5"), "foreground")
        real.focus(); time.sleep(0.4)
        active = real.is_focused and not u.IsIconic(main)
    except RuntimeError as e:
        active = False; print("        ->", e)
    if not active:
        print("  SKIP  send/scan/cursor: o Windows negou o foco")
    else:
        check("focus", u.GetForegroundWindow(), main)
        focus(0)
        check("send", keys(got(lambda: real.keyboard.press("a"))), [(KD, 65), (CH, typed("a")), (KU, 65)])
        check("send: shift+a", (CH, typed("A")) in keys(got(lambda: real.keyboard.press("shift+a"))), True)
        rows = got(lambda: real.keyboard.press("up"))
        check("send: raw input estendido", [(r[1], r[2]) for r in rows if r[0] == "raw"], [("72", "2"), ("72", "3")])
        rows = got(lambda: real.keyboard.press("a", method="scan"))
        check("scan: raw input", [(r[1], r[2]) for r in rows if r[0] == "raw"], [("30", "0"), ("30", "1")])
        check("scan: tecla", keys(rows), [(KD, 65), (CH, typed("a")), (KU, 65)])
        check("scan: seta", int(got(lambda: real.keyboard.press("up", method="scan"))[1][3]) >> 16, 0x0148)
        check("send: unicode", [c for m, c in keys(got(lambda: real.keyboard.write("é€"))) if m == CH], [0xE9, 0x20AC])
        real.keyboard.down("f8"); check("is_pressed", pk.keyboard.is_pressed("f8"), True)
        real.keyboard.up("f8"); check("is_pressed solta", pk.keyboard.is_pressed("f8"), False)
        focus(2); real.keyboard.write("", mode="settext")
        for state in (0, 1):  # com e sem Caps Lock; no fim volta como estava
            was = caps()
            if was != state: real.keyboard.press("capslock")
            time.sleep(0.05)
            real.keyboard.write("", mode="settext"); real.keyboard.write("Oi 1!", mode="keys"); got(lambda: None)
            check(f"send: keys no campo (caps {state})", edit_text(), "Oi 1!")
            if was != state: real.keyboard.press("capslock")
            time.sleep(0.05)
        focus(0)
        for m in ("send", "cursor"):
            p = wt.POINT(123, 45); u.ClientToScreen(main, ctypes.byref(p))
            real.mouse.move(123, 45, method=m)
            check(f"{m}: move", pk.mouse.position, (p.x, p.y))
            time.sleep(u.GetDoubleClickTime() / 1000 + 0.1)  # senao vira clique duplo
            rows = got(lambda: real.mouse.click(124, 46, method=m))
            check(f"{m}: clique", [(int(r[1], 16), xy(r[3])) for r in rows if r[1] in ("0x201", "0x202")], [(LD, (124, 46)), (LU, (124, 46))])
        real.mouse.move(20, 20)
        real.mouse.move(220, 80, duration=0.2)
        p = wt.POINT(220, 80); u.ClientToScreen(main, ctypes.byref(p))
        check("send: move com duracao", pk.mouse.position, (p.x, p.y))
        rows = got(lambda: real.mouse.drag((50, 50), (200, 90), duration=0.1))
        d = [r for r in rows if r[1] in ("0x201", "0x202")]
        check("send: arrasto", [(int(r[1], 16), xy(r[3])) for r in d], [(LD, (50, 50)), (LU, (200, 90))])
        check("send: roda", [ctypes.c_short(int(r[2]) >> 16).value for r in got(lambda: real.mouse.scroll(1, 100, 50)) if r[1] == "0x20a"], [120])
        check("send: duplo clique", [int(r[1], 16) for r in got(lambda: real.mouse.click(100, 50, count=2)) if r[1] in ("0x201", "0x203")], [LD, LDBL])
        a = pk.mouse.position; real.mouse.move_by(5, 0); b = pk.mouse.position
        check("move_by", b[0] > a[0] and b[1] == a[1], True)
        real.mouse.move(50, 50)
        a = pk.mouse.position; t = time.perf_counter()
        real.mouse.move_by(60, 0, duration=0.2); t = time.perf_counter() - t; b = pk.mouse.position
        check("move_by com duracao", (b[0] > a[0] and b[1] == a[1], 0.19 < t < 0.7), (True, True))
        def tap(): real.keyboard.press("f8", hold_time=0.05)
        timer = threading.Timer(0.3, tap); timer.start()
        check("keyboard.wait", pk.keyboard.wait("f8", timeout=3), True)
        timer.join()
        real.keyboard.down("f8"); time.sleep(0.05)
        check("keyboard.wait: ja apertada nao conta", pk.keyboard.wait("f8", timeout=0.2), False)
        real.keyboard.up("f8")
        timer = threading.Timer(0.3, tap); timer.start(); t = time.perf_counter()
        count = inp.repeat("f5", interval=0.05, stop="f8"); t = time.perf_counter() - t
        timer.join(); got(lambda: None)
        check("repeat ate a tecla", (count >= 1, t < 1.5), (True, True))
        def real_hold():
            with real.keyboard.hold("shift"): real.mouse.click(100, 50)
        time.sleep(u.GetDoubleClickTime() / 1000 + 0.1)
        check("send: hold + clique", [int(r[2]) for r in got(real_hold) if r[1] == "0x201"], [5])
        check("send: hold solta", pk.keyboard.is_pressed("shift"), False)
        raises("clique real fora do alvo", RuntimeError, lambda: real.mouse.click(-150, 50), "under the cursor")

    print("— nomes antigos ainda funcionam (com aviso) —")
    def old(name, fn, want):
        """Nome antigo: mesmo resultado, com DeprecationWarning."""
        with warnings.catch_warnings(record=True) as ws:
            warnings.simplefilter("always")
            res = fn()
        warned = any(issubclass(x.category, DeprecationWarning) and "0.9.0" in str(x.message) for x in ws)
        check(name, (res, warned), (want, True))
    old("press", lambda: keys(got(lambda: inp.press("f5"))), [(KD, 116), (KU, 116)])
    old("key_down/key_up", lambda: keys(got(lambda: (inp.key_down("f5"), inp.key_up("f5")))), [(KD, 116), (KU, 116)])
    def old_hold():
        with inp.hold("shift") as same: same.press("f5")
    old("hold", lambda: keys(got(old_hold)), [(KD, 16), (KD, 116), (KU, 116), (KU, 16)])
    old("write", lambda: [r[2] for r in got(lambda: inp.write("x"))], ["120"])
    old("click", lambda: [int(r[1], 16) for r in got(lambda: inp.click(100, 50))], [MOVE, LD, LU])
    old("mouse_down/up", lambda: [int(r[1], 16) for r in got(lambda: (inp.mouse_down(100, 50), inp.mouse_up()), "0x200")], [LD, LU])
    old("move_to", lambda: [int(r[1], 16) for r in got(lambda: inp.move_to(10, 10))], [MOVE])
    old("drag", lambda: [int(r[1], 16) for r in got(lambda: inp.drag(100, 50, 300, 150, duration=0.05), "0x200")], [LD, LU])
    old("drag_path", lambda: [int(r[1], 16) for r in got(lambda: inp.drag_path([(1, 1), (5, 5)], duration=0), "0x200")], [LD, LU])
    old("scroll", lambda: [int(r[1], 16) for r in got(lambda: inp.scroll(1, 100, 50), "0x200")], [0x20A])
    old("passo antigo", lambda: [int(r[1], 16) for r in got(lambda: inp.sequence([("click", 100, 50)]), "0x200")], [LD, LU])
    old("passo antigo drag", lambda: [int(r[1], 16) for r in got(lambda: inp.sequence([("drag", 100, 50, 300, 150, "left", 0.05)]), "0x200")], [LD, LU])
    old("is_foreground", lambda: inp.is_foreground, inp.is_focused)
    old("key_pressed", lambda: pk.key_pressed("f24"), False)
    old("wait_key", lambda: pk.wait_key("f24", timeout=0.05), False)
    old("mouse_pos", lambda: pk.mouse_pos(), pk.mouse.position)

    print("— erros —")
    raises("drag_path curto", ValueError, lambda: inp.mouse.drag_path([(1, 1)]), "2 points")
    raises("repeat sem fim", ValueError, lambda: inp.repeat("a"), "times")
    raises("passo desconhecido", ValueError, lambda: inp.sequence([("release_all",)]), "unknown step")
    raises("passo vazio", ValueError, lambda: inp.sequence([()]), "unknown step")
    raises("passo invalido", ValueError, lambda: inp.sequence([None]), "invalid step")
    raises("pausa negativa", ValueError, lambda: inp.sequence([-1]), "pause")
    raises("gap negativo", ValueError, lambda: inp.keyboard.press("a", gap=-1), "gap")
    raises("wait_key desconhecida", ValueError, lambda: pk.keyboard.wait("nada"), "unknown key")
    raises("tecla desconhecida", ValueError, lambda: inp.keyboard.press("nada"), "unknown key")
    raises("combo invalido", ValueError, lambda: inp.keyboard.press("ctrl+nada"))
    raises("metodo desconhecido", ValueError, lambda: inp.keyboard.press("a", method="x"), "unknown method")
    raises("botao desconhecido", ValueError, lambda: inp.mouse.click(1, 1, "z"), "unknown button")
    raises("mouse.wait: botao desconhecido", ValueError, lambda: pk.mouse.wait("z"), "unknown button")
    raises("passo com nome errado", ValueError, lambda: inp.sequence([("mouse.press", 1)]), "unknown step")
    raises("post sem alvo", ValueError, lambda: pk.Input(method="post"), "target")
    raises("metodo de mensagem sem alvo", ValueError, lambda: pk.Input().keyboard.press("a", method="post"), "target")
    raises("clique sem posicao", ValueError, lambda: pk.Input(TITLE).mouse.click(), "required")
    raises("so x", ValueError, lambda: inp.mouse.click(1))
    raises("hold negativo", ValueError, lambda: inp.keyboard.press("a", hold_time=-1), "hold")
    raises("hold nan", ValueError, lambda: inp.keyboard.press("a", hold_time=float("nan")))
    raises("coordenada gigante", ValueError, lambda: inp.mouse.click(1e9, 0), "coordinate")
    raises("roda gigante", ValueError, lambda: inp.mouse.scroll(1e6, 1, 1))
    raises("modo desconhecido", ValueError, lambda: inp.keyboard.write("a", mode="x"), "unknown mode")
    raises("keys sem tecla no layout", ValueError, lambda: inp.keyboard.write("日", mode="keys"), "char")
    raises("titulo inexistente", RuntimeError, lambda: pk.Input("nao_existe_xyz"), "not found")
    raises("hwnd inexistente", RuntimeError, lambda: pk.Input(hwnd=0x7FFFFFFF), "not found")
    raises("pause em scan", ValueError, lambda: real.keyboard.press("pause", method="scan") if active else pk.Input().keyboard.press("pause", method="scan"), "scan code")
    proc.terminate(); proc.wait(); time.sleep(0.2)
    raises("alvo fechado", RuntimeError, lambda: inp.keyboard.press("a"), "closed")
finally:
    proc.kill(); proc.wait()
print(f"\nRESULTADO: {ok} passaram, {fail} falharam")
sys.exit(1 if fail else 0)
