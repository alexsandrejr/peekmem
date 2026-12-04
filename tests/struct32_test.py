"""pk.Struct contra um alvo de 32 bits: os ponteiros de 4 bytes de "pointer",
"pointer_string", "gcc_string" e "msvc_string".

Roda o target_proc.py num Python de 32 bits e le com o peekmem deste Python (64 bits),
como um bot lendo um jogo de 32 bits. Os offsets vem do proprio alvo.

    python tests/struct32_test.py C:\\caminho\\python32\\python.exe
    (ou a variavel PEEKMEM_PY32 com o caminho)
"""
import json, os, subprocess, sys, tempfile, time
import peekmem as pk

HERE = os.path.dirname(os.path.abspath(__file__))
PY32 = sys.argv[1] if len(sys.argv) > 1 else os.environ.get("PEEKMEM_PY32")
if not PY32:
    sys.exit("passe o python.exe de 32 bits (argumento ou PEEKMEM_PY32)")

ok = fail = 0
def check(name, got, want):
    global ok, fail
    good = got == want
    ok, fail = ok + good, fail + (not good)
    print(f"  {'PASS' if good else 'FAIL'}  {name:<32} got={got!r} want={want!r}")

TMP = tempfile.mkdtemp()
INFO, STATUS = os.path.join(TMP, "info.json"), os.path.join(TMP, "status.txt")
target = subprocess.Popen([PY32, os.path.join(HERE, "target_proc.py"), INFO, STATUS])
try:
    for _ in range(200):
        if os.path.exists(INFO) and os.path.getsize(INFO) > 0: break
        time.sleep(0.05)
    time.sleep(0.2)
    a = json.load(open(INFO))
    p = pk.Process(target.pid)

    print("-- alvo --")
    check("peekmem em 64 bits", sys.maxsize > 2**32, True)
    check("alvo de 32 bits", (p.is_64bit, a["pointer_size"]), (False, 4))
    E, SIZE, o = a["ents"], a["ent_size"], a["ent_offsets"]
    check("layout de 32 bits", (SIZE, o["next"], o["id"], o["pname"], o["gcc"], o["msvc"]), (84, 0, 4, 48, 52, 60))

    print("-- Struct --")
    S = pk.Struct({"next": (o["next"], "pointer"), "id": (o["id"], "uint32"), "hp": (o["hp"], "int32"),
                   "hp_pct": (o["hp_pct"], "float32"), "alive": (o["alive"], "bool"),
                   "pos": (o["pos"], "vector3"), "name": (o["name"], "string", 16),
                   "pname": (o["pname"], "pointer_string"), "gcc": (o["gcc"], "gcc_string"),
                   "dono": (o["msvc"], "msvc_string")})
    e0 = p.read_struct(E, S)
    check("read_struct", {k: e0[k] for k in ("id", "hp", "alive", "pos", "name", "pname", "gcc", "dono")},
          {"id": 100, "hp": 35, "alive": True, "pos": (0.5, 0.0, 0.0), "name": "Pikachu",
           "pname": "PIKACHU", "gcc": "Pikachu", "dono": "Ash"})
    check("pointer de 4 bytes", (e0["next"], e0["_address"]), (E + SIZE, E))
    check("float32", round(e0["hp_pct"], 2), 0.7)
    names = lambda ds: [d and d["name"] for d in ds]
    check("msvc_string longa", p.read_struct(E + SIZE, S)["dono"], "Professor Carvalho")
    check("gcc_string segue o tamanho", p.read_struct(E + SIZE, S)["gcc"], "Charmander")
    check("pointer_string max", p.read_struct(E, pk.Struct({"p": (o["pname"], "pointer_string", 4)}))["p"], "PIKA")
    check("read_structs", names(p.read_structs([E + 2 * SIZE, E, E + SIZE], S)),
          ["Bulbasaur", "Pikachu", "Charmander"])
    check("read_structs skip", names(p.read_structs([E, 0x10, E + 2 * SIZE], S, errors="skip")),
          ["Pikachu", None, "Bulbasaur"])
    arr = p.read_struct_array(E, S, 3, SIZE)
    check("read_struct_array", ([d["id"] for d in arr], arr[2]["_address"]), ([100, 101, 102], E + 2 * SIZE))
    check("walk", names(p.walk(E, S, "next")), ["Pikachu", "Charmander", "Bulbasaur"])
    check("walk limit/end", (names(p.walk(E, S, "next", limit=2)), names(p.walk(E, S, "next", end=E + 2 * SIZE))),
          (["Pikachu", "Charmander"], ["Pikachu", "Charmander"]))

    # o no do unordered_map do GCC, como no PXG: +0 proximo, +4 chave, +8 valor (ponteiro)
    NO = pk.Struct({"proximo": (0, "pointer"), "chave": (4, "uint32"), "valor": (8, "pointer")})
    no = p.read_struct(E, NO)
    check("no do GCC (+0, +4, +8)", (no["proximo"], no["chave"]), (E + SIZE, 100))

    print("-- write_struct --")
    p.write_struct(E + 2 * SIZE, S, hp=-7, name="Venusaur", id=7)
    e2 = p.read_struct(E + 2 * SIZE, S)
    check("write_struct", (e2["hp"], e2["name"], e2["id"], e2["gcc"]), (-7, "Venusaur", 7, "Bulbasaur"))
    p.write_struct(E + 2 * SIZE, S, next=E)  # escreve 4 bytes: vira um anel
    check("write pointer de 4 bytes", p.read_uint32(E + 2 * SIZE + o["next"]), E)
    check("vizinho intacto", p.read_uint32(E + 2 * SIZE + o["id"]), 7)
    check("read_pointer de 4 bytes", p.read_pointer(E + 2 * SIZE), E)
    check("follow de 4 bytes", p.follow(E, [0, 0, o["id"]]), E + 2 * SIZE + o["id"])
    check("walk anel", names(p.walk(E, S, "next")), ["Pikachu", "Charmander", "Venusaur"])
    p.write_struct(E + 2 * SIZE, S, next=0x10)
    check("walk errors=stop", names(p.walk(E, S, "next", errors="stop")), ["Pikachu", "Charmander", "Venusaur"])
    try:
        p.write_struct(E, S, next=2**32); check("pointer acima de 32 bits", "sem excecao", "erro")
    except OverflowError as e:
        check("pointer acima de 32 bits", "erro", "erro"); print("        ->", e)
finally:
    target.kill(); target.wait()
print(f"\nRESULTADO: {ok} passaram, {fail} falharam")
sys.exit(1 if fail else 0)
