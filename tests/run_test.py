import json, os, struct, subprocess, sys, tempfile, time
import peekmem as pk
import warnings
# nome antigo esquecido no teste vira erro (os antigos sao testados no fim)
warnings.simplefilter("error", DeprecationWarning)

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
    check("read_f32",   round(p.read_float32(a["f32"]), 3), 123.456)
    check("read_i32",   p.read_int32(a["i32"]), 1337)
    check("read_u8",    p.read_uint8(a["u8"]), 200)
    check("read_bool",  p.read_bool(a["u8"]), True)
    check("read_vec3",  tuple(round(x,1) for x in p.read_vector3(a["vec3"])), (1.5,-2.5,3.5))
    check("read_string", p.read_string(a["text"], 32), "PEEKMEM_HELLO")
    check("read_bytes", p.read_bytes(a["patt"]+1, 3), b"\x48\x8b\x05")

    print("\n-- cadeia de ponteiros --")
    addr = p.follow(a["chain"], [0, 0, 0])
    check("follow", p.read_int32(addr), 4242)

    print("\n-- scan --")
    hit = p.scan("48 8B 05 ?? ?? ?? ??", start=a["patt"], size=64)
    check("scan (offset)", None if hit is None else hit - a["patt"], 1)
    check("scan ausente", p.scan("DE AD C0 DE FA CE", start=a["patt"], size=64), None)
    multi = p.scan_all("48 8B 05", start=a["patt"], size=64)
    check("scan_all", len(multi) >= 1, True)

    print("\n-- batch --")
    mixed = [a["i32"], a["f32"], a["i32"]]  # fora de ordem e com repetido
    check("read_many ordem", p.read_many(mixed, "bytes", 4), [p.read_bytes(x, 4) for x in mixed])
    check("read_many sobrepoe", p.read_many([a["patt"]+2, a["patt"]], "bytes", 3), [b"\x8b\x05\xde", b"\x00\x48\x8b"])
    idx = list(range(0, 20000, 3))[::-1]
    check("read_many float32 denso", p.read_many([a["arr"]+4*i for i in idx], "float32") == [float(i) for i in idx], True)
    idx = list(range(0, 20000, 1500))  # buracos grandes: nao agrupa no Windows
    check("read_many float32 esparso", p.read_many([a["arr"]+4*i for i in idx], "float32") == [float(i) for i in idx], True)
    check("read_many vazio", p.read_many([], "bytes", 4), [])
    check("read_many size 0", p.read_many([a["i32"]], "bytes", 0), [b""])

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
        except pk.MemoryAccessError:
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
    check("scan modulo: base", p.scan(hexa(magic), MODULE), base)
    # bytes a cavalo na fronteira entre duas regioes do modulo
    want = None
    for r in mod[1:]:
        b = p.read_bytes(r[0] - 16, 32)
        if any(b[:16]) and any(b[16:]):
            want, pat = r[0] - 16, b; break
    if want is None:  # fronteiras so com padding: usa 32 bytes da ultima regiao
        want = mod[-1][0] ; pat = p.read_bytes(want, 32)
    hit = p.scan(hexa(pat), MODULE)
    check("scan modulo: adiante", hit is not None and hit <= want and p.read_bytes(hit, 32) == pat, True)
    check("scan modulo: ausente", p.scan(hexa(os.urandom(24)), MODULE), None)

    SIG = hexa(bytes.fromhex("8877665544332211" "01ffeeddccbbaa99"))
    check("scan regioes", p.scan(SIG), a["sig"])
    check("scan regioes rw-", p.scan(SIG, prot="rw-"), a["sig"])
    check("scan regioes r-x", p.scan(SIG, prot="r-x"), None)
    check("scan regioes ausente", p.scan(hexa(os.urandom(24))), None)

    MANY = hexa(bytes.fromhex("78695a4b3c2d1e0f" "f0e1d2c3b4a59687"))
    copies = [a["many"], a["many"] + 16, a["many"] + 32]
    check("scan regioes all", p.scan_all(MANY), copies)
    check("scan regioes all rw-", p.scan_all(MANY, prot="rw-"), copies)
    check("scan regioes all ausente", p.scan_all(hexa(os.urandom(24))), [])
    allmod = p.scan_all(hexa(magic), MODULE)
    check("scan modulo all", allmod[0] == base and all(p.read_bytes(x, 16) == magic for x in allmod), True)
    check("scan modulo all ausente", p.scan_all(hexa(os.urandom(24)), MODULE), [])

    print("\n-- listas --")
    check("list_processes", (a["pid"], "python.exe") in [(i, n.lower()) for i, n in pk.list_processes()], True)
    mods = p.modules()
    check("modules", [b for n, b, _ in mods if n.lower() == MODULE], [base])
    check("modules tamanhos", all(b > 0 and s > 0 for _, b, s in mods), True)

    print("\n-- escrita (o alvo precisa VER a mudanca) --")
    p.write_float32(a["f32"], 999.5)
    check("write_f32 relido", round(p.read_float32(a["f32"]), 3), 999.5)
    # o alvo reescreve o arquivo a cada 50 ms: repete ate ver o valor (ou 5 s),
    # porque uma leitura unica pode cair no instante em que ele esta vazio
    seen, limit = None, time.time() + 5
    while seen != "999.5" and time.time() < limit:
        time.sleep(0.05)
        with open(STATUS) as fh: seen = fh.read()
    check("alvo confirma", seen, "999.5")

    p.write_int32(a["i32"], -5)
    check("write_i32", p.read_int32(a["i32"]), -5)
    p.write_vector3(a["vec3"], (9.0, 8.0, 7.0))
    check("write_vec3", tuple(round(x,1) for x in p.read_vector3(a["vec3"])), (9.0,8.0,7.0))
    p.write_bytes(a["patt"]+1, b"\xAA\xBB\xCC")
    check("write_bytes", p.read_bytes(a["patt"]+1, 3), b"\xAA\xBB\xCC")

    w = a["wbuf"]
    p.write_many([(w, b"AB"), (w + 2, b"CD"), (w + 10, b"XY"), (w, b"Z"), (w + 20, b"")])  # colados, buraco, repetido
    check("write_many", p.read_bytes(w, 12), b"ZBCD\0\0\0\0\0\0XY")
    p.write_many([])
    p.write_string(w + 30, "olá")
    check("write_string", p.read_string(w + 30), "olá")
    p.write_string(w + 30, "XX", nul=False)
    check("write_string sem NUL", p.read_string(w + 30), "XXá")
    try:
        p.write_many([(w + 40, b"ok"), (0x10, b"no"), (w + 44, b"??")])
        check("write_many c/ invalido", "sem excecao", "MemoryAccessError")
    except pk.MemoryAccessError as e:
        check("write_many c/ invalido", "0x0000000000000010" in str(e), True)
        check("write_many para no erro", (p.read_bytes(w + 40, 2), p.read_bytes(w + 44, 2)), (b"ok", b"\0\0"))

    print("\n-- arrays e batch tipado --")
    check("read_array_f32", p.read_array(a["arr"], "float32", 20000) == [float(i) for i in range(20000)], True)
    check("read_array vazio", p.read_array(a["arr"], "float32", 0), [])
    for t, f in [("int8", "b"), ("uint8", "B"), ("int16", "h"), ("uint16", "H"), ("int32", "i"), ("uint32", "I"),
                 ("int64", "q"), ("uint64", "Q"), ("float32", "f"), ("float64", "d"), ("pointer", "Q"), ("pointer32", "I")]:
        vals = [-1, 2, -100] if t.startswith(("int", "float")) else [1, 2, 100]
        p.write_bytes(w, struct.pack(f"<3{f}", *vals))
        n = struct.calcsize("<" + f)
        check(f"read_array {t}", p.read_array(w, t, 3), vals)
        check(f"read_many {t}", p.read_many([w + 2 * n, w], t), [vals[2], vals[0]])

    print("\n-- UTF-16 --")
    check("read_string utf-16", p.read_string(a["wide"], 10, "utf-16"), "Olá, 世界")
    p.write_bytes(w, b"\xff" * 64)
    p.write_string(w, "é😀", encoding="utf-16")
    check("write_string utf-16", (p.read_string(w, 8, "utf-16"), p.read_bytes(w, 10)), ("é😀", "é😀\0".encode("utf-16-le") + b"\xff\xff"))
    p.write_string(w, "X", nul=False, encoding="utf-16")
    check("write_string utf-16 sem NUL", p.read_string(w, 8, "utf-16"), "X😀")
    check("read_string utf-16 max", p.read_string(a["wide"], 3, "utf-16"), "Olá")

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
        p32.write_uint32(m, m + 0x100)
        p32.write_uint32(m + 4, 0xFFFFFFFF)  # lixo ao lado: read_pointer leria 8 bytes
        p32.write_uint32(m + 0x110, m + 0x200)
        check("read_pointer32", p32.read_pointer32(m), m + 0x100)
        check("follow32", p32.follow32(m, [0, 0x10, 0x8]), m + 0x208)
        check("chain32 offset negativo", p32.follow32(m + 4, [0xFFFFFFFC, 0x10, 0]), m + 0x200)
        check("chain32 vazia", p32.follow32(m, []), m)
        try:
            p32.follow32(m, [0x300, 0]); check("chain32 nulo", "sem excecao", "MemoryAccessError")
        except pk.MemoryAccessError as e:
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

    print("\n-- nomes novos (0.8.0) --")
    exe = os.path.basename(sys.executable)
    check("Process pelo nome", pk.Process(exe).is_alive, True)
    check("read_matrix4", p.read_matrix4(a["arr"]), [float(i) for i in range(16)])
    check("read_array uint8: lista", p.read_array(a["text"], "uint8", 2), [ord("P"), ord("E")])
    check("read_string UTF16", p.read_string(a["wide"], 10, encoding="UTF16"), "Olá, 世界")
    p.write_string(w, "abc", encoding="utf8")
    check("write_string utf8", p.read_string(w, 8), "abc")
    check("scan com modulo", p.scan(hexa(magic), MODULE), base)
    # o write_bytes acima trocou o padrao por AA BB CC
    check("scan_all com faixa", p.scan_all("AA BB CC", start=a["patt"], size=64), [a["patt"] + 1])
    p.write_bool(w, True)
    check("write_bool", (p.read_bool(w), p.read_uint8(w)), (True, 1))
    for name, fn in [("tipo desconhecido", lambda: p.read_array(w, "int", 1)),
                     ("tipo no read_many", lambda: p.read_many([w], "f32")),
                     ("bytes sem size", lambda: p.read_many([w], "bytes")),
                     ("size sem bytes", lambda: p.read_many([w], "int32", 4)),
                     ("encoding desconhecido", lambda: p.read_string(w, 4, "latin-1")),
                     ("encoding na escrita", lambda: p.write_string(w, "a", encoding="ascii")),
                     ("scan modulo e faixa", lambda: p.scan("90", MODULE, start=w, size=4)),
                     ("scan so start", lambda: p.scan("90", start=w)),
                     ("scan so size", lambda: p.scan_all("90", size=4)),
                     ("scan modulo e prot", lambda: p.scan_all("90", MODULE, prot="rw-"))]:
        try:
            fn(); check(name, "sem excecao", "ValueError")
        except ValueError as e:
            check(name, "ValueError", "ValueError"); print(f"        -> {e}")

    print("\n-- nomes antigos ainda funcionam (com aviso) --")
    def old(name, fn, want):
        """Nome antigo: mesmo resultado, com DeprecationWarning."""
        with warnings.catch_warnings(record=True) as ws:
            warnings.simplefilter("always")
            res = fn()
        warned = any(issubclass(x.category, DeprecationWarning) and "0.9.0" in str(x.message) for x in ws)
        check(name, (res, warned), (want, True))
    for t, new in [("i8", "int8"), ("u8", "uint8"), ("i16", "int16"), ("u16", "uint16"), ("i32", "int32"),
                   ("u32", "uint32"), ("i64", "int64"), ("u64", "uint64"), ("f32", "float32"), ("f64", "float64")]:
        old(f"write_{t}", lambda: (getattr(p, f"write_{t}")(w, 7), getattr(p, f"read_{new}")(w))[1], 7)
        old(f"read_{t}", lambda: getattr(p, f"read_{t}")(w), 7)
        if t not in ("i8", "u8"):
            old(f"read_array_{t}", lambda: getattr(p, f"read_array_{t}")(w, 1), [7])
            old(f"read_batch_{t}", lambda: getattr(p, f"read_batch_{t}")([w, w]), [7, 7])
    old("read_batch", lambda: p.read_batch([w], 2), p.read_many([w], "bytes", 2))
    old("write_batch", lambda: (p.write_batch([(w, b"hi")]), p.read_bytes(w, 2))[1], b"hi")
    old("read_ptr", lambda: p.read_ptr(w), p.read_pointer(w))
    old("read_ptr32", lambda: p.read_ptr32(w), p.read_pointer32(w))
    old("write_vec3", lambda: (p.write_vec3(w, (1.0, 2.0, 3.0)), p.read_vector3(w))[1], (1.0, 2.0, 3.0))
    old("read_vec3", lambda: p.read_vec3(w), (1.0, 2.0, 3.0))
    old("read_mat4", lambda: p.read_mat4(a["arr"]), p.read_matrix4(a["arr"]))
    old("write_wstring", lambda: (p.write_wstring(w, "Oi"), p.read_string(w, 8, "utf-16"))[1], "Oi")
    old("read_wstring", lambda: p.read_wstring(a["wide"], 3), "Olá")
    old("read_string(max=)", lambda: p.read_string(a["text"], max=4), "PEEK")
    old("read_ptr_chain", lambda: p.read_ptr_chain(a["chain"], [0, 0, 0]), p.follow(a["chain"], [0, 0, 0]))
    old("read_ptr_chain32", lambda: p.read_ptr_chain32(a["chain"], []), a["chain"])
    old("list_modules", lambda: p.list_modules(), p.modules())
    old("aob_scan", lambda: p.aob_scan("AA BB CC", a["patt"], 64), a["patt"] + 1)
    old("aob_scan_all", lambda: p.aob_scan_all("AA BB CC", a["patt"], 64), [a["patt"] + 1])
    old("aob_scan_module", lambda: p.aob_scan_module(MODULE, hexa(magic)), base)
    old("aob_scan_module_all", lambda: p.aob_scan_module_all(MODULE, hexa(magic)), allmod)
    old("aob_scan_regions", lambda: p.aob_scan_regions(SIG, "rw-"), a["sig"])
    old("aob_scan_regions_all", lambda: p.aob_scan_regions_all(MANY), copies)
    old("Process.from_name", lambda: type(pk.Process.from_name(exe)), pk.Process)
    old("open_process", lambda: type(pk.open_process(exe)), pk.Process)
    old("pk.MemoryError", lambda: pk.MemoryError, pk.MemoryAccessError)

    print("\n-- erros nao sao silenciosos --")
    for name, fn in [("endereco invalido", lambda: p.read_int32(0x10)),
                     ("read_string gigante", lambda: p.read_string(a["text"], 2**60)),
                     ("read_string > isize", lambda: p.read_string(a["text"], 2**63)),
                     ("scan gigante",  lambda: p.scan("90", start=a["patt"], size=2**60)),
                     ("scan_all gigante", lambda: p.scan_all("90", start=a["patt"], size=2**60)),
                     ("_all generico demais", lambda: p.scan_all("00")),
                     ("_all prot invalida", lambda: p.scan_all("90", prot="abc")),
                     ("_all modulo ausente", lambda: p.scan_all("90", "nope.dll")),
                     ("prot invalida",     lambda: p.scan("90", prot="abc")),
                     ("scan modulo ausente", lambda: p.scan("90", "nope.dll")),
                     ("batch c/ invalido", lambda: p.read_many([a["i32"], 0x10, 0x20], "bytes", 4)),
                     ("batch fim do espaco", lambda: p.read_many([2**64-2, 2**64-1], "bytes", 4)),
                     ("batch overflow",    lambda: p.read_many([a["i32"]]*4, "bytes", 2**62)),
                     ("batch gigante",     lambda: p.read_many([a["i32"]]*2, "bytes", 2**60)),
                     ("array gigante",     lambda: p.read_array(a["arr"], "float32", 2**58)),
                     ("array overflow",    lambda: p.read_array(a["arr"], "float64", 2**62)),
                     ("array invalido",    lambda: p.read_array(0x10, "int32", 4)),
                     ("read_string utf-16 gigante", lambda: p.read_string(a["wide"], 2**60, "utf-16")),
                     ("protect invalido",  lambda: p.protect(a["wbuf"], 8, "xyz")),
                     ("protect nao mapeado", lambda: p.protect(0x10, 8, "rw-")),
                     ("alloc zero",        lambda: p.alloc(0)),
                     ("free invalido",     lambda: p.free(0x10)),
                     ("modulo inexistente", lambda: p.module_base("nope.dll")),
                     ("processo pelo nome inexistente", lambda: pk.Process("nao_existe_xyz.exe")),
                     ("padrao invalido",    lambda: p.scan("ZZ", start=a["patt"], size=64))]:
        try:
            fn(); check(name, "sem excecao", "MemoryAccessError")
        except pk.MemoryAccessError as e:
            check(name, type(e).__name__, "MemoryAccessError")
            print(f"        -> {e}")

    try:
        pk.Process(999999); check("pid inexistente", "sem excecao", "MemoryAccessError")
    except pk.MemoryAccessError:
        check("pid inexistente", "MemoryAccessError", "MemoryAccessError")

    check("pid_by_name(None)", pk.pid_by_name("nao_existe_xyz"), None)
    proc.terminate(); proc.wait(); time.sleep(0.3)
    try:
        p.scan(SIG); check("processo morto", "sem excecao", "MemoryAccessError")
    except pk.MemoryAccessError as e:
        check("processo morto", "MemoryAccessError", "MemoryAccessError")
        print(f"        -> {e}")
finally:
    proc.terminate(); proc.wait()

print(f"\n{'='*52}\nRESULTADO: {ok} passaram, {fail} falharam\n{'='*52}")
sys.exit(1 if fail else 0)
