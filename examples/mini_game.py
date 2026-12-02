"""Alvo do exemplo: um "jogo" que move bolinhas. O estado fica num struct em C,
marcado por uma assinatura que o overlay_demo.py procura na memoria."""
import ctypes, math, os, time
import tkinter as tk

COUNT, W, H = 6, 800, 600


class Entity(ctypes.Structure):
    _fields_ = [("x", ctypes.c_float), ("y", ctypes.c_float), ("hp", ctypes.c_float)]


class World(ctypes.Structure):
    _fields_ = [("sig1", ctypes.c_uint64), ("sig2", ctypes.c_uint64),
                ("count", ctypes.c_uint32), ("entities", Entity * COUNT)]


ctypes.windll.user32.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))
world = World(0x1122334455667788, 0x99AABBCCDDEEFF01, COUNT)
root = tk.Tk()
root.title("peekmem mini game")
root.geometry(f"{W}x{H}+150+150")
canvas = tk.Canvas(root, bg="#203040", highlightthickness=0)
canvas.pack(fill="both", expand=True)
balls = [canvas.create_oval(0, 0, 0, 0, fill="#80a0c0") for _ in range(COUNT)]


def tick():
    t = time.time()
    for i, e in enumerate(world.entities):
        e.x = W / 2 + math.cos(t * 0.5 + i) * (100 + 45 * i)
        e.y = H / 2 + math.sin(t * 0.7 + i) * (60 + 30 * i)
        e.hp = 50 + 50 * math.sin(t + i)
        canvas.coords(balls[i], e.x - 15, e.y - 15, e.x + 15, e.y + 15)
    root.after(16, tick)


tick()
root.update()
print(os.getpid(), flush=True)  # o overlay_demo.py le daqui
root.mainloop()
