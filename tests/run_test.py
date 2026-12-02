import json, os, struct, subprocess, sys, tempfile, time
import peekmem as pk

HERE = os.path.dirname(os.path.abspath(__file__))
TMP = tempfile.gettempdir()
INFO, STATUS = os.path.join(TMP, "pm_info.json"), os.path.join(TMP, "pm_status.txt")
# modulo que com certeza esta carregado no processo-alvo
MODULE = "python.exe"
for f in (INFO, STATUS):
    if os.path.exists(f): os.remove(f)

proc = subprocess.Popen([sys.executable, os.path.join(HERE, "target_proc.py"), INFO, STATUS])
for _ in range(100):
    if os.path.exists(INFO) and os.path.getsize(INFO) > 0: break
    time.sleep(0.05)
time.sleep(0.2)
a = json.load(open(INFO))

ok = fail = 0
def check(name, got, want):
    global ok, fail
    good = got == want
    ok, fail = ok + good, fail + (not good)
    print(f"  {'PASS' if good else 'FAIL'}  {name:<22} got={got!r} want={want!r}")

try:
    p = pk.Process(a["pid"])
    print(f"\nProcess aberto: {p!r}  (pid alvo {a['pid']})\n")

    print("-- leitura tipada --")
    check("read_f32",   round(p.read_f32(a["f32"]), 3), 123.456)
    check("read_i32",   p.read_i32(a["i32"]), 1337)
    check("read_u8",    p.read_u8(a["u8"]), 200)
    check("read_bool",  p.read_bool(a["u8"]), True)
    check("read_vec3",  tuple(round(x,1) for x in p.read_vec3(a["vec3"])), (1.5,-2.5,3.5))
    check("read_string", p.read_string(a["text"], 32), "PEEKMEM_HELLO")
    check("read_bytes", p.read_bytes(a["patt"]+1, 3), b"\x48\x8b\x05")

    print("\n-- cadeia de ponteiros --")
    addr = p.read_ptr_chain(a["chain"], [0, 0, 0])
    check("read_ptr_chain", p.read_i32(addr), 4242)

    print("\n-- aob_scan --")
    hit = p.aob_scan("48 8B 05 ?? ?? ?? ??", a["patt"], 64)
    check("aob_scan (offset)", None if hit is None else hit - a["patt"], 1)
    check("aob_scan ausente", p.aob_scan("DE AD C0 DE FA CE", a["patt"], 64), None)
    multi = p.aob_scan_all("48 8B 05", a["patt"], 64)
    check("aob_scan_all", len(multi) >= 1, True)

    print("\n-- batch --")
    mixed = [a["i32"], a["f32"], a["i32"]]  # fora de ordem e com repetido
    check("read_batch ordem", p.read_batch(mixed, 4), [p.read_bytes(x, 4) for x in mixed])
    check("read_batch sobrepoe", p.read_batch([a["patt"]+2, a["patt"]], 3), [b"\x8b\x05\xde", b"\x00\x48\x8b"])
    idx = list(range(0, 20000, 3))[::-1]
    check("batch_f32 denso", p.read_batch_f32([a["arr"]+4*i for i in idx]) == [float(i) for i in idx], True)
    idx = list(range(0, 20000, 1500))  # buracos grandes: nao agrupa no Windows
    check("batch_f32 esparso", p.read_batch_f32([a["arr"]+4*i for i in idx]) == [float(i) for i in idx], True)
    check("read_batch vazio", p.read_batch([], 4), [])
    check("read_batch size 0", p.read_batch([a["i32"]], 0), [b""])

    print("\n-- modulo --")
    base = p.module_base(MODULE)
    check("module_base > 0", base > 0, True)
    check("module_base cache", p.module_base(MODULE), base)

    print("\n-- regioes / scan de modulo --")
    regs = p.regions()
    inside = [r for r in regs if r[0] <= a["f32"] < r[0] + r[1]]
    check("regiao do f32", [r[2] for r in inside], ["rw-"])
    check("regioes ordenadas", regs == sorted(regs), True)
    check("base do modulo legivel", any(r[0] == base for r in regs), True)
    def legivel(r):
        try:
            p.read_bytes(r[0], 1); return True
        except pk.MemoryError:
            return False
    mod = []  # regioes coladas a partir da base do modulo
    end = base
    for r in regs:
        if r[0] == end:
            mod.append(r); end += r[1]
    check("modulo com 2+ regioes", len(mod) >= 2, True)
    check("regioes legiveis", [r for r in regs if not legivel(r)], [])
    hexa = lambda b: " ".join(f"{x:02X}" for x in b)
    magic = p.read_bytes(base, 16)
    check("scan modulo: base", p.aob_scan_module(MODULE, hexa(magic)), base)
    # bytes a cavalo na fronteira entre duas regioes do modulo
    want = None
    for r in mod[1:]:
        b = p.read_bytes(r[0] - 16, 32)
        if any(b[:16]) and any(b[16:]):
            want, pat = r[0] - 16, b; break
    if want is None:  # fronteiras so com padding: usa 32 bytes da ultima regiao
        want = mod[-1][0] ; pat = p.read_bytes(want, 32)
    hit = p.aob_scan_module(MODULE, hexa(pat))
    check("scan modulo: adiante", hit is not None and hit <= want and p.read_bytes(hit, 32) == pat, True)
    check("scan modulo: ausente", p.aob_scan_module(MODULE, hexa(os.urandom(24))), None)

    SIG = hexa(bytes.fromhex("8877665544332211" "01ffeeddccbbaa99"))
    check("scan regioes", p.aob_scan_regions(SIG), a["sig"])
    check("scan regioes rw-", p.aob_scan_regions(SIG, "rw-"), a["sig"])
    check("scan regioes r-x", p.aob_scan_regions(SIG, "r-x"), None)
    check("scan regioes ausente", p.aob_scan_regions(hexa(os.urandom(24))), None)

    MANY = hexa(bytes.fromhex("78695a4b3c2d1e0f" "f0e1d2c3b4a59687"))
    copies = [a["many"], a["many"] + 16, a["many"] + 32]
    check("scan regioes all", p.aob_scan_regions_all(MANY), copies)
    check("scan regioes all rw-", p.aob_scan_regions_all(MANY, "rw-"), copies)
    check("scan regioes all ausente", p.aob_scan_regions_all(hexa(os.urandom(24))), [])
    allmod = p.aob_scan_module_all(MODULE, hexa(magic))
    check("scan modulo all", allmod[0] == base and all(p.read_bytes(x, 16) == magic for x in allmod), True)
    check("scan modulo all ausente", p.aob_scan_module_all(MODULE, hexa(os.urandom(24))), [])

    print("\n-- listas --")
    check("list_processes", (a["pid"], "python.exe") in [(i, n.lower()) for i, n in pk.list_processes()], True)
    mods = p.list_modules()
    check("list_modules", [b for n, b, _ in mods if n.lower() == MODULE], [base])
    check("list_modules tamanhos", all(b > 0 and s > 0 for _, b, s in mods), True)

    print("\n-- escrita (o alvo precisa VER a mudanca) --")
    p.write_f32(a["f32"], 999.5)
    check("write_f32 relido", round(p.read_f32(a["f32"]), 3), 999.5)
    # o alvo reescreve o arquivo a cada 50 ms: repete ate ver o valor (ou 5 s),
    # porque uma leitura unica pode cair no instante em que ele esta vazio
    seen, limit = None, time.time() + 5
    while seen != "999.5" and time.time() < limit:
        time.sleep(0.05)
        with open(STATUS) as fh: seen = fh.read()
    check("alvo confirma", seen, "999.5")

    p.write_i32(a["i32"], -5)
    check("write_i32", p.read_i32(a["i32"]), -5)
    p.write_vec3(a["vec3"], (9.0, 8.0, 7.0))
    check("write_vec3", tuple(round(x,1) for x in p.read_vec3(a["vec3"])), (9.0,8.0,7.0))
    p.write_bytes(a["patt"]+1, b"\xAA\xBB\xCC")
    check("write_bytes", p.read_bytes(a["patt"]+1, 3), b"\xAA\xBB\xCC")

    w = a["wbuf"]
    p.write_batch([(w, b"AB"), (w + 2, b"CD"), (w + 10, b"XY"), (w, b"Z"), (w + 20, b"")])  # colados, buraco, repetido
    check("write_batch", p.read_bytes(w, 12), b"ZBCD\0\0\0\0\0\0XY")
    p.write_batch([])
    p.write_string(w + 30, "olá")
    check("write_string", p.read_string(w + 30), "olá")
    p.write_string(w + 30, "XX", nul=False)
    check("write_string sem NUL", p.read_string(w + 30), "XXá")
    try:
        p.write_batch([(w + 40, b"ok"), (0x10, b"no"), (w + 44, b"??")])
        check("write_batch c/ invalido", "sem excecao", "MemoryError")
    except pk.MemoryError as e:
        check("write_batch c/ invalido", "0x0000000000000010" in str(e), True)
        check("write_batch para no erro", (p.read_bytes(w + 40, 2), p.read_bytes(w + 44, 2)), (b"ok", b"\0\0"))

    print("\n-- arrays e batch tipado --")
    check("read_array_f32", p.read_array_f32(a["arr"], 20000) == [float(i) for i in range(20000)], True)
    check("read_array vazio", p.read_array_f32(a["arr"], 0), [])
    for t, f in [("i16", "h"), ("u16", "H"), ("i32", "i"), ("u32", "I"), ("i64", "q"), ("u64", "Q"), ("f32", "f"), ("f64", "d")]:
        vals = [1, 2, 100] if t[0] == "u" else [-1, 2, -100]
        p.write_bytes(w, struct.pack(f"<3{f}", *vals))
        n = struct.calcsize("<" + f)
        check(f"read_array_{t}", getattr(p, f"read_array_{t}")(w, 3), vals)
        check(f"read_batch_{t}", getattr(p, f"read_batch_{t}")([w + 2 * n, w]), [vals[2], vals[0]])

    print("\n-- UTF-16 --")
    check("read_wstring", p.read_wstring(a["wide"], 10), "Olá, 世界")
    p.write_bytes(w, b"\xff" * 64)
    p.write_wstring(w, "é😀")
    check("write_wstring", (p.read_wstring(w, 8), p.read_bytes(w, 10)), ("é😀", "é😀\0".encode("utf-16-le") + b"\xff\xff"))
    p.write_wstring(w, "X", nul=False)
    check("write_wstring sem NUL", p.read_wstring(w, 8), "X😀")
    check("read_wstring max", p.read_wstring(a["wide"], 3), "Olá")

    print("\n-- protecao e alocacao --")
    m = p.alloc(8192)
    prot_at = lambda addr: [r[2] for r in p.regions() if r[0] <= addr < r[0] + r[1]]
    check("alloc", (p.read_bytes(m, 4), prot_at(m)), (b"\0" * 4, ["rw-"]))
    check("protect devolve antiga", p.protect(m, 4096, "r--"), "rw-")
    check("protect vale", (prot_at(m), prot_at(m + 4096)), (["r--"], ["rw-"]))
    for prot in ["r-x", "rwx", "--x", "---"]:
        p.protect(m, 4096, prot)
        check(f"protect {prot}", prot_at(m), [prot] if prot[0] == "r" else [])
    check("protect restaura", (p.protect(m, 4096, "rw-"), prot_at(m)), ("---", ["rw-"]))
    p.free(m)
    check("free", prot_at(m), [])

    print("\n-- informacoes e 32 bits --")
    check("is_alive", p.is_alive, True)
    check("is_64bit", p.is_64bit, sys.maxsize > 2**32)
    cmd32 = os.path.join(os.environ["SystemRoot"], "SysWOW64", "cmd.exe")
    sub32 = subprocess.Popen([cmd32], stdin=subprocess.PIPE, stdout=subprocess.DEVNULL)
    try:
        p32 = pk.Process(sub32.pid)
        check("is_64bit (32 bits)", p32.is_64bit, False)
        check("path", os.path.samefile(p32.path, cmd32), True)
        m = p32.alloc(4096)
        check("alloc 32 bits", m < 2**32, True)
        p32.write_u32(m, m + 0x100)
        p32.write_u32(m + 4, 0xFFFFFFFF)  # lixo ao lado: read_ptr leria 8 bytes
        p32.write_u32(m + 0x110, m + 0x200)
        check("read_ptr32", p32.read_ptr32(m), m + 0x100)
        check("read_ptr_chain32", p32.read_ptr_chain32(m, [0, 0x10, 0x8]), m + 0x208)
        check("chain32 offset negativo", p32.read_ptr_chain32(m + 4, [0xFFFFFFFC, 0x10, 0]), m + 0x200)
        check("chain32 vazia", p32.read_ptr_chain32(m, []), m)
        try:
            p32.read_ptr_chain32(m, [0x300, 0]); check("chain32 nulo", "sem excecao", "MemoryError")
        except pk.MemoryError as e:
            check("chain32 nulo", "null pointer at hop 0" in str(e), True)
        sub32.kill(); sub32.wait()
        check("is_alive (fechado)", p32.is_alive, False)
    finally:
        sub32.kill(); sub32.wait()

    print("\n-- world_to_screen --")
    # camera na origem olhando para +z: w = z, x e y divididos por z
    row = [1,0,0,0, 0,1,0,0, 0,0,1,0, 0,0,1,0]
    col = [row[i * 4 + j] for j in range(4) for i in range(4)]
    for layout, mat in [("row", row), ("column", col)]:
        w2s = lambda pos: pk.world_to_screen(mat, pos, 800, 600, layout)
        check(f"centro {layout}", w2s((0, 0, 10)), (400.0, 300.0))
        check(f"direita e acima {layout}", w2s((5, 5, 10)), (600.0, 150.0))
        check(f"atras {layout}", w2s((5, 5, -10)), None)
    shift = [1,0,0,2, 0,1,0,0, 0,0,1,0, 0,0,0,1]  # desloca x em 2
    check("translacao", pk.world_to_screen(shift, (-2, 0, 0), 800, 600, "row"), (400.0, 300.0))
    for name, args in [("layout", (row, (0, 0, 1), 8, 6, "x")), ("matriz curta", (row[:9], (0, 0, 1), 8, 6))]:
        try:
            pk.world_to_screen(*args); check(f"w2s {name} invalido", "sem excecao", "ValueError")
        except ValueError:
            check(f"w2s {name} invalido", "ValueError", "ValueError")

    print("\n-- erros nao sao silenciosos --")
    for name, fn in [("endereco invalido", lambda: p.read_i32(0x10)),
                     ("read_string gigante", lambda: p.read_string(a["text"], 2**60)),
                     ("read_string > isize", lambda: p.read_string(a["text"], 2**63)),
                     ("aob_scan gigante",  lambda: p.aob_scan("90", a["patt"], 2**60)),
                     ("aob_scan_all gigante", lambda: p.aob_scan_all("90", a["patt"], 2**60)),
                     ("_all generico demais", lambda: p.aob_scan_regions_all("00")),
                     ("_all prot invalida", lambda: p.aob_scan_regions_all("90", "abc")),
                     ("_all modulo ausente", lambda: p.aob_scan_module_all("nope.dll", "90")),
                     ("prot invalida",     lambda: p.aob_scan_regions("90", "abc")),
                     ("scan modulo ausente", lambda: p.aob_scan_module("nope.dll", "90")),
                     ("batch c/ invalido", lambda: p.read_batch([a["i32"], 0x10, 0x20], 4)),
                     ("batch fim do espaco", lambda: p.read_batch([2**64-2, 2**64-1], 4)),
                     ("batch overflow",    lambda: p.read_batch([a["i32"]]*4, 2**62)),
                     ("batch gigante",     lambda: p.read_batch([a["i32"]]*2, 2**60)),
                     ("array gigante",     lambda: p.read_array_f32(a["arr"], 2**58)),
                     ("array overflow",    lambda: p.read_array_f64(a["arr"], 2**62)),
                     ("array invalido",    lambda: p.read_array_i32(0x10, 4)),
                     ("read_wstring gigante", lambda: p.read_wstring(a["wide"], 2**60)),
                     ("protect invalido",  lambda: p.protect(a["wbuf"], 8, "xyz")),
                     ("protect nao mapeado", lambda: p.protect(0x10, 8, "rw-")),
                     ("alloc zero",        lambda: p.alloc(0)),
                     ("free invalido",     lambda: p.free(0x10)),
                     ("modulo inexistente", lambda: p.module_base("nope.dll")),
                     ("padrao invalido",    lambda: p.aob_scan("ZZ", a["patt"], 64))]:
        try:
            fn(); check(name, "sem excecao", "MemoryError")
        except pk.MemoryError as e:
            check(name, type(e).__name__, "MemoryError")
            print(f"        -> {e}")

    try:
        pk.Process(999999); check("pid inexistente", "sem excecao", "MemoryError")
    except pk.MemoryError:
        check("pid inexistente", "MemoryError", "MemoryError")

    check("pid_by_name(None)", pk.pid_by_name("nao_existe_xyz"), None)
    proc.terminate(); proc.wait(); time.sleep(0.3)
    try:
        p.aob_scan_regions(SIG); check("processo morto", "sem excecao", "MemoryError")
    except pk.MemoryError as e:
        check("processo morto", "MemoryError", "MemoryError")
        print(f"        -> {e}")
finally:
    proc.terminate(); proc.wait()

print(f"\n{'='*52}\nRESULTADO: {ok} passaram, {fail} falharam\n{'='*52}")
sys.exit(1 if fail else 0)
