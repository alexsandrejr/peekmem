"""Descobre qual metodo de entrada uma janela aceita: manda a mesma tecla por cada um
e voce olha qual funcionou. Sem argumentos, lista as janelas.

    python examples/input_probe.py "Titulo da janela" [tecla]
"""
import sys
import time
import peekmem as pk

if len(sys.argv) < 2:
    for hwnd, pid, cls, title in pk.list_windows():
        if title:
            print(f"{hwnd:>10}  pid {pid:<6}  {cls:<30}  {title}")
    sys.exit(__doc__)

title, key = sys.argv[1], sys.argv[2] if len(sys.argv) > 2 else "a"
inp = pk.Input(title, partial=True)
print("controles:", pk.list_windows(inp.hwnd))

for method in ("post", "message", "attach", "send", "scan"):
    print(f"{method}: {key!r} em 3 s...")
    time.sleep(3)
    try:
        if method in ("send", "scan"):
            inp.focus()  # estes dois so vao para quem esta em primeiro plano
        inp.keyboard.press(key, method=method)
    except (RuntimeError, ValueError) as e:
        print("  falhou:", e)
