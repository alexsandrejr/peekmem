"""Le a memoria de outro processo e desenha por cima da janela dele (Windows).

    pip install peekmem
    python examples/overlay_demo.py

Abre o mini_game.py, acha o estado dele com AOB scan e mostra caixa, vida e linha
de cada bolinha. Feche a janela do jogo para sair.
"""
import os, struct, subprocess, sys
import peekmem as pk

GAME = os.path.join(os.path.dirname(os.path.abspath(__file__)), "mini_game.py")
SIGNATURE = struct.pack("<QQ", 0x1122334455667788, 0x99AABBCCDDEEFF01).hex(" ")
COUNT_OFFSET, ENTITIES_OFFSET, ENTITY_SIZE = 16, 20, 12

game = subprocess.Popen([sys.executable, GAME], stdout=subprocess.PIPE, text=True)
try:
    pid = int(game.stdout.readline())
    proc = pk.Process(pid)
    world = proc.scan(SIGNATURE, prot="rw-")
    if world is None:
        sys.exit("assinatura nao encontrada")
    count = proc.read_uint32(world + COUNT_OFFSET)
    # x, y e hp de todas as entidades: uma leitura junta por quadro
    fields = [world + ENTITIES_OFFSET + i * ENTITY_SIZE + f for i in range(count) for f in (0, 4, 8)]
    print(f"pid {pid}, world em {world:#x}, {count} entidades")

    ov = pk.Overlay(proc)
    while ov.frame():
        try:
            values = proc.read_many(fields, "float32")
        except pk.MemoryAccessError:
            break  # o jogo fechou no meio do quadro
        width, height = ov.size
        for x, y, hp in zip(values[0::3], values[1::3], values[2::3]):
            color = "lime" if hp > 50 else "red"
            ov.rect(x - 20, y - 20, 40, 40, color, thickness=2)
            ov.line(width / 2, height, x, y + 20, (255, 255, 255, 96))
            ov.text(x, y - 40, f"HP {hp:.0f}", color=color, align="center", outline=True)
finally:
    game.kill()
