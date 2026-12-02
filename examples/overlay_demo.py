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


def find_world(proc):
    """Procura a assinatura nas regioes de leitura e escrita."""
    for start, size, prot in proc.regions():
        if prot != "rw-":
            continue
        try:
            hit = proc.aob_scan(SIGNATURE, start, size)
        except pk.MemoryError:
            continue  # o alvo liberou a regiao depois do regions()
        if hit is not None:
            return hit
    return None


game = subprocess.Popen([sys.executable, GAME], stdout=subprocess.PIPE, text=True)
try:
    pid = int(game.stdout.readline())
    proc = pk.Process(pid)
    world = find_world(proc)
    if world is None:
        sys.exit("assinatura nao encontrada")
    count = proc.read_u32(world + COUNT_OFFSET)
    # x, y e hp de todas as entidades: um batch por quadro
    fields = [world + ENTITIES_OFFSET + i * ENTITY_SIZE + f for i in range(count) for f in (0, 4, 8)]
    print(f"pid {pid}, world em {world:#x}, {count} entidades")

    ov = pk.Overlay(pid)
    while ov.begin():
        try:
            values = proc.read_batch_f32(fields)
        except pk.MemoryError:
            break  # o jogo fechou no meio do quadro
        width, height = ov.size
        for x, y, hp in zip(values[0::3], values[1::3], values[2::3]):
            color = 0x40FF40FF if hp > 50 else 0xFF4040FF
            ov.rect(x - 20, y - 20, 40, 40, color, thickness=2)
            ov.line(width / 2, height, x, y + 20, 0xFFFFFF60)
            ov.text(x - 20, y - 40, f"HP {hp:.0f}", size=14, color=color)
        ov.end()
finally:
    game.kill()
