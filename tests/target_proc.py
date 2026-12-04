import ctypes, json, os, sys, time

# valores plantados na memoria, com referencias mantidas vivas
f32   = ctypes.c_float(123.456)
i32   = ctypes.c_int32(1337)
u8    = ctypes.c_uint8(200)
vec3  = (ctypes.c_float * 3)(1.5, -2.5, 3.5)
text  = ctypes.create_string_buffer(b"PEEKMEM_HELLO")
patt  = ctypes.create_string_buffer(b"\x00\x48\x8b\x05\xde\xad\xbe\xef\x11", 9)

# cadeia de ponteiros: p1 -> p2 -> val
val = ctypes.c_int32(4242)
p2  = ctypes.c_void_p(ctypes.addressof(val))
p1  = ctypes.c_void_p(ctypes.addressof(p2))

# vetor grande pro teste de batch (passa de 1024 enderecos e de 64 KB)
arr = (ctypes.c_float * 20000)(*range(20000))

# assinatura que so existe neste endereco: como ints, nao aparece em constantes
sig = (ctypes.c_uint64 * 2)(0x1122334455667788, 0x99AABBCCDDEEFF01)
# tres copias de outra assinatura, pros scans _all
many = (ctypes.c_uint64 * 6)(*[0x0F1E2D3C4B5A6978, 0x8796A5B4C3D2E1F0] * 3)
wbuf = (ctypes.c_uint8 * 64)()
wide = ctypes.create_unicode_buffer("Olá, 世界")

# entidades (Struct): tres nos de uma lista ligada, num vetor seguido. Os offsets
# comentados sao os de 64 bits; num Python de 32 bits os ponteiros tem 4 bytes e o
# layout muda (o struct32_test.py le os offsets do info).
P = ctypes.sizeof(ctypes.c_void_p)
class Ent(ctypes.Structure):
    _fields_ = [("next", ctypes.c_void_p),      # 0
                ("id", ctypes.c_uint32),        # 8
                ("hp", ctypes.c_int32),         # 12
                ("hp_pct", ctypes.c_float),     # 16
                ("alive", ctypes.c_uint8),      # 20
                ("pos", ctypes.c_float * 3),    # 24
                ("name", ctypes.c_char * 16),   # 36
                ("pname", ctypes.c_char_p),     # 56
                ("gcc", ctypes.c_size_t * 2),   # 64: letras, tamanho
                ("msvc", ctypes.c_uint8 * (16 + 2 * P))]  # 80: 16 bytes, tamanho, capacidade
assert P == 4 or (ctypes.sizeof(Ent) == 112 and Ent.msvc.offset == 80)
ents = (Ent * 3)()
keep = []  # textos vivos
def cstr(b):
    buf = ctypes.create_string_buffer(b); keep.append(buf); return buf
for i, (n, hp, owner) in enumerate([(b"Pikachu", 35, b"Ash"), (b"Charmander", 39, b"Professor Carvalho"),
                                    (b"Bulbasaur", 45, b"Brock")]):
    e = ents[i]
    e.next = ctypes.addressof(ents[i + 1]) if i < 2 else 0
    e.id, e.hp, e.hp_pct, e.alive = 100 + i, hp, hp / 50, i != 1
    e.pos[:] = [i + 0.5, -i, 2.0 * i]
    e.name = n
    e.pname = ctypes.cast(cstr(n.upper()), ctypes.c_char_p)
    g = cstr(n + b"-gcc")  # o tamanho corta o "-gcc": prova que vale o tamanho, nao o zero
    e.gcc[0], e.gcc[1] = ctypes.addressof(g), len(n)
    m = bytearray(16 + 2 * P)
    if len(owner) < 16:  # curta: dentro do objeto
        m[:len(owner)] = owner; cap = 15
    else:
        m[:P] = ctypes.addressof(cstr(owner)).to_bytes(P, "little"); cap = 31
    m[16:16 + P], m[16 + P:] = len(owner).to_bytes(P, "little"), cap.to_bytes(P, "little")
    e.msvc[:] = m

info = {
    "ents":  ctypes.addressof(ents),
    "ent_size": ctypes.sizeof(Ent),
    "ent_offsets": {name: getattr(Ent, name).offset for name, _ in Ent._fields_},
    "pointer_size": P,
    "pid":   os.getpid(),
    "f32":   ctypes.addressof(f32),
    "i32":   ctypes.addressof(i32),
    "u8":    ctypes.addressof(u8),
    "vec3":  ctypes.addressof(vec3),
    "text":  ctypes.addressof(text),
    "patt":  ctypes.addressof(patt),
    "arr":   ctypes.addressof(arr),
    "sig":   ctypes.addressof(sig),
    "many":  ctypes.addressof(many),
    "wbuf":  ctypes.addressof(wbuf),
    "wide":  ctypes.addressof(wide),
    "chain": ctypes.addressof(p1),
}
with open(sys.argv[1], "w") as fh:
    json.dump(info, fh)

# fica vivo e reporta o que ELE ve no proprio f32 (prova de escrita real)
status = sys.argv[2]
for _ in range(300):
    with open(status, "w") as fh:
        fh.write(repr(round(f32.value, 3)))
    time.sleep(0.05)
