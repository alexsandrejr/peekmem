"""Type stubs do peekmem — dao autocomplete e type-check no PyCharm.

Os nomes antigos (0.7.0) sairam na 0.9.0."""

import os
from typing import (Any, Callable, ContextManager, Dict, Iterator, List, Literal, Mapping,
                    Optional, Sequence, Tuple, Union, overload)

__version__: str

class MemoryAccessError(Exception):
    """Leitura, escrita ou abertura de processo que falhou (com endereco e motivo)."""

IntType = Literal["int8", "uint8", "int16", "uint16", "int32", "uint32", "int64", "uint64",
                  "pointer", "pointer32"]
FloatType = Literal["float32", "float64"]
Encoding = Literal["utf-8", "utf-16"]
Protection = Literal["r--", "rw-", "r-x", "rwx"]
# private: heap, pilha, alloc; image: exe e dll; mapped: arquivo ou memoria compartilhada
RegionKind = Literal["private", "image", "mapped"]

FieldType = Literal["int8", "uint8", "int16", "uint16", "int32", "uint32", "int64", "uint64",
                    "float32", "float64", "bool", "pointer", "pointer32", "vector3", "bytes",
                    "string", "pointer_string", "gcc_string", "msvc_string"]

class Struct:
    """O mapa de uma entidade: {nome: (offset, tipo)} ou {nome: (offset, tipo, tamanho)}.

    Tamanho: obrigatorio em "bytes" e "string" (texto dentro do objeto); em "pointer_string",
    "gcc_string" e "msvc_string" e o maximo de caracteres (padrao 256). Os de ponteiro seguem
    o alvo: 4 bytes num processo de 32 bits, 8 num de 64. "pointer32" e sempre 4."""
    def __init__(self, fields: Mapping[str, Union[Tuple[int, FieldType], Tuple[int, FieldType, int]]],
                 encoding: Literal["utf-8", "latin-1", "utf-16"] = "utf-8",
                 oversize: Literal["cut", "empty"] = "cut") -> None:
        """oversize: gcc_string ou msvc_string com tamanho acima do maximo vem cortado ("cut")
        ou "" ("empty", para objeto ja liberado, com lixo no tamanho)."""
    @property
    def names(self) -> List[str]: ...
    def __len__(self) -> int: ...

# cada campo com seu valor, mais "_address": o endereco do objeto
Entity = Dict[str, Any]

class Process:
    pid: int
    @property
    def is_alive(self) -> bool: ...
    @property
    def is_64bit(self) -> bool:
        """False = 32 bits ("pointer", read_pointer e follow ja usam 4 bytes)."""
    @property
    def path(self) -> str: ...

    def __init__(self, target: Union[str, int]) -> None:
        """Abre pelo nome do executavel ("game.exe") ou pelo PID."""

    # bytes crus
    def read_bytes(self, address: int, size: int) -> bytes: ...
    def write_bytes(self, address: int, data: bytes) -> None: ...

    # numeros (Cheat Engine entre parenteses)
    def read_int8(self, address: int) -> int:
        """1 byte, com sinal."""
    def read_uint8(self, address: int) -> int:
        """1 byte, sem sinal (Byte)."""
    def read_int16(self, address: int) -> int:
        """2 bytes, com sinal (2 Bytes)."""
    def read_uint16(self, address: int) -> int:
        """2 bytes, sem sinal."""
    def read_int32(self, address: int) -> int:
        """4 bytes, com sinal (4 Bytes)."""
    def read_uint32(self, address: int) -> int:
        """4 bytes, sem sinal."""
    def read_int64(self, address: int) -> int:
        """8 bytes, com sinal (8 Bytes)."""
    def read_uint64(self, address: int) -> int:
        """8 bytes, sem sinal."""
    def read_float32(self, address: int) -> float:
        """4 bytes, numero com virgula (Float)."""
    def read_float64(self, address: int) -> float:
        """8 bytes, numero com virgula (Double)."""
    def read_bool(self, address: int) -> bool: ...
    def read_pointer(self, address: int) -> int:
        """Ponteiro do tamanho do alvo: 8 bytes, ou 4 num processo de 32 bits."""
    def read_pointer32(self, address: int) -> int:
        """Sempre 4 bytes."""

    def write_int8(self, address: int, value: int) -> None: ...
    def write_uint8(self, address: int, value: int) -> None: ...
    def write_int16(self, address: int, value: int) -> None: ...
    def write_uint16(self, address: int, value: int) -> None: ...
    def write_int32(self, address: int, value: int) -> None: ...
    def write_uint32(self, address: int, value: int) -> None: ...
    def write_int64(self, address: int, value: int) -> None: ...
    def write_uint64(self, address: int, value: int) -> None: ...
    def write_float32(self, address: int, value: float) -> None: ...
    def write_float64(self, address: int, value: float) -> None: ...
    def write_bool(self, address: int, value: bool) -> None: ...

    # varios de uma vez
    @overload
    def read_array(self, address: int, type: IntType, count: int) -> List[int]: ...
    @overload
    def read_array(self, address: int, type: FloatType, count: int) -> List[float]: ...
    def write_array(self, address: int, type: Union[IntType, FloatType],
                    values: Sequence[Union[int, float]]) -> None:
        """O par de read_array, numa escrita so. Confere tudo antes: OverflowError se um valor
        nao cabe no tipo, e nada e escrito."""
    @overload
    def read_many(self, addresses: Sequence[int], type: IntType) -> List[int]: ...
    @overload
    def read_many(self, addresses: Sequence[int], type: FloatType) -> List[float]: ...
    @overload
    def read_many(self, addresses: Sequence[int], type: Literal["bytes"], size: int) -> List[bytes]: ...
    def write_many(self, items: Sequence[Tuple[int, bytes]]) -> None: ...

    # compostos
    def read_vector3(self, address: int) -> Tuple[float, float, float]: ...
    def write_vector3(self, address: int, value: Tuple[float, float, float]) -> None: ...
    def read_matrix4(self, address: int) -> List[float]: ...
    # max_len: bytes em UTF-8, pares de bytes em UTF-16
    def read_string(self, address: int, max_len: int = 64, encoding: Encoding = "utf-8") -> str: ...
    def write_string(self, address: int, text: str, nul: bool = True,
                     encoding: Encoding = "utf-8") -> None: ...
    def read_gcc_string(self, address: int, max_len: int = 256,
                        encoding: Literal["utf-8", "latin-1", "utf-16"] = "utf-8") -> str:
        """std::string do GCC: ponteiro das letras e tamanho, do tamanho do ponteiro do alvo.
        "" se o tamanho passa de max_len caracteres."""
    def follow(self, base: int, offsets: Sequence[int]) -> int:
        """Cadeia de ponteiros: le um ponteiro em cada offset menos o ultimo, que so e somado.
        Ponteiros do tamanho do alvo (num de 32 bits, igual a follow32)."""
    def follow32(self, base: int, offsets: Sequence[int]) -> int:
        """Sempre ponteiros de 4 bytes; a soma da a volta em 4 GB."""

    # entidades: varios campos de tipos diferentes numa leitura so
    def read_struct(self, address: int, layout: Struct) -> Entity: ...
    @overload
    def read_structs(self, addresses: Sequence[int], layout: Struct,
                     errors: Literal["raise"] = "raise") -> List[Entity]: ...
    @overload
    def read_structs(self, addresses: Sequence[int], layout: Struct,
                     errors: Literal["skip"]) -> List[Optional[Entity]]:
        """errors="skip": o endereco que falhar vira None."""
    def read_struct_array(self, address: int, layout: Struct, count: int, stride: int) -> List[Entity]:
        """count objetos seguidos, um a cada stride bytes (vetor do jogo)."""
    def walk(self, first: int, layout: Struct, next: str, *, limit: int = 10000,
             end: Optional[int] = None, errors: Literal["raise", "stop"] = "raise") -> List[Entity]:
        """Lista ligada: segue o campo next. Para no 0, ao voltar ao primeiro, em end ou em limit."""
    def write_struct(self, address: int, layout: Struct, /, **values: Any) -> None:
        """Escreve so os campos dados: write_struct(addr, S, hp=100, name="Ash")."""

    # modulos e regioes
    def module_base(self, name: str) -> int: ...
    def modules(self) -> List[Tuple[str, int, int]]: ...
    def clear_module_cache(self) -> None: ...
    @overload
    def regions(self, detail: Literal[False] = False) -> List[Tuple[int, int, str]]: ...
    @overload
    def regions(self, detail: Literal[True]) -> List[Tuple[int, int, str, RegionKind]]:
        """(inicio, tamanho, protecao, tipo)."""

    # protecao (devolve a anterior) e alocacao
    def protect(self, address: int, size: int, prot: str) -> str: ...
    def alloc(self, size: int, prot: Protection = "rw-") -> int: ...
    def free(self, address: int) -> None: ...

    # scan: num modulo, numa faixa (start e size) ou, sem nada, na memoria toda
    # align: so enderecos multiplos dele (1, 2, 4, 8...); 1 aceita todos
    # kind: so regioes desse tipo, como prot (so na busca pela memoria toda)
    def scan(self, pattern: str, module: Optional[str] = None, *, start: Optional[int] = None,
             size: Optional[int] = None, prot: Optional[Protection] = None,
             align: int = 1, kind: Optional[RegionKind] = None) -> Optional[int]: ...
    def scan_all(self, pattern: str, module: Optional[str] = None, *, start: Optional[int] = None,
                 size: Optional[int] = None, prot: Optional[Protection] = None,
                 align: int = 1, kind: Optional[RegionKind] = None) -> List[int]: ...
    def scan_value(self, value: Union[int, float], type: Union[IntType, FloatType],
                   module: Optional[str] = None, *, start: Optional[int] = None,
                   size: Optional[int] = None, prot: Optional[Protection] = None,
                   align: Optional[int] = None, kind: Optional[RegionKind] = None) -> List[int]:
        """Todos os enderecos que guardam value no tipo dado ("pointer" segue o alvo). Onde
        procura: como no scan. align: sem ele, o tamanho do tipo; 1 acha os desalinhados."""

# 0xRRGGBBAA, um nome ("red", "lime"...), "#RRGGBB", "#RRGGBBAA", (r, g, b) ou (r, g, b, a)
Color = Union[int, str, Tuple[int, int, int], Tuple[int, int, int, int]]
# PID, nome do executavel ("game.exe"), titulo da janela, ou objeto com .pid (pk.Process, Popen)
WindowTarget = Union[int, str, "Process", Any]

class Image:
    """O que load_image devolve: serve em qualquer overlay."""
    @property
    def path(self) -> "os.PathLike[str]": ...
    @property
    def width(self) -> int: ...
    @property
    def height(self) -> int: ...

class Overlay:
    """Desenho transparente por cima de uma janela: while ov.frame(): ov.rect(...)"""

    # partial: basta um pedaco do titulo; hwnd: a janela direto, no lugar de target
    def __init__(self, target: Optional[WindowTarget] = None, foreground_only: bool = True, *,
                 hwnd: Optional[int] = None, partial: bool = False) -> None: ...
    @property
    def size(self) -> Tuple[int, int]: ...
    def frame(self) -> bool:
        """while ov.frame(): mostra o quadro anterior e comeca o proximo; False quando a janela fecha."""
    def begin(self) -> bool:
        """Jeito manual: comeca um quadro."""
    def end(self) -> None:
        """Jeito manual: mostra o quadro de begin()."""
    def world_to_screen(self, matrix: Sequence[float], pos: Tuple[float, float, float],
                        layout: Literal["column", "row"] = "column") -> Optional[Tuple[float, float]]:
        """Como pk.world_to_screen, com o tamanho do overlay. None = atras da camera."""
    def rect(self, x: float, y: float, width: float, height: float, color: Optional[Color] = None,
             thickness: float = 1.0, fill: bool = False) -> None: ...
    def line(self, x1: float, y1: float, x2: float, y2: float, color: Optional[Color] = None,
             thickness: float = 1.0) -> None: ...
    def circle(self, x: float, y: float, radius: float, color: Optional[Color] = None,
               thickness: float = 1.0, fill: bool = False) -> None: ...
    def text(self, x: float, y: float, text: str, size: float = 14.0,
             color: Optional[Color] = None, font: str = "Segoe UI",
             align: Literal["left", "center", "right"] = "left",
             outline: Union[bool, Color, None] = None) -> None:
        """outline=True: contorno preto de 1 px (ou passe a cor)."""
    def text_size(self, text: str, size: float = 14.0,
                  font: str = "Segoe UI") -> Tuple[float, float]: ...
    def load_image(self, path: Union[str, "os.PathLike[str]"]) -> Image:
        """Opcional: carrega antes e diz o tamanho. image("x.png", ...) tambem carrega."""
    def image(self, image: Union[str, "os.PathLike[str]", Image], x: float, y: float,
              width: Optional[float] = None, height: Optional[float] = None,
              opacity: float = 1.0) -> None: ...

Key = Union[str, int]
Button = Literal["left", "right", "middle", "x1", "x2"]
Method = Literal["send", "scan", "cursor", "post", "message", "attach"]
Point = Tuple[float, float]

class Mouse:
    """alvo.mouse ou peekmem.mouse. Coordenadas da area cliente do alvo (da tela, sem alvo)."""
    def click(self, x: Optional[float] = None, y: Optional[float] = None, button: Button = "left",
              count: int = 1, hold_time: float = 0.06, interval: float = 0.06,
              method: Optional[Method] = None) -> None: ...
    def down(self, x: Optional[float] = None, y: Optional[float] = None, button: Button = "left",
             method: Optional[Method] = None) -> None: ...
    def up(self, x: Optional[float] = None, y: Optional[float] = None, button: Button = "left",
           method: Optional[Method] = None) -> None: ...
    def move(self, x: float, y: float, duration: float = 0.0,
             method: Optional[Method] = None) -> None: ...
    def move_by(self, dx: int, dy: int, duration: float = 0.0) -> None:
        """Move o mouse de verdade a partir de onde esta (camera de jogo)."""
    def drag(self, start: Point, end: Point, button: Button = "left", duration: float = 0.2,
             hold_time: float = 0.06, method: Optional[Method] = None) -> None: ...
    def drag_path(self, points: Sequence[Point], button: Button = "left", duration: float = 0.2,
                  hold_time: float = 0.06, method: Optional[Method] = None) -> None: ...
    def scroll(self, amount: float, x: Optional[float] = None, y: Optional[float] = None,
               horizontal: bool = False, method: Optional[Method] = None) -> None: ...
    @property
    def position(self) -> Tuple[int, int]: ...
    def is_pressed(self, button: Button = "left") -> bool: ...
    def wait(self, button: Button = "left", timeout: Optional[float] = None) -> bool: ...

class Keyboard:
    """alvo.keyboard ou peekmem.keyboard. Tecla: "a", "f1", "ctrl+shift+a", "sc:1e" ou codigo."""
    def press(self, key: Key, hold_time: float = 0.06, method: Optional[Method] = None,
              gap: float = 0.0) -> None: ...
    def down(self, key: Key, method: Optional[Method] = None) -> None: ...
    def up(self, key: Key, method: Optional[Method] = None) -> None: ...
    def hold(self, key: Key, method: Optional[Method] = None) -> ContextManager["Keyboard"]: ...
    # mode: char, keys, replace ou settext
    def write(self, text: str, interval: float = 0.0,
              mode: Literal["char", "keys", "replace", "settext"] = "char",
              method: Optional[Method] = None) -> None: ...
    def is_pressed(self, key: Key) -> bool: ...
    def wait(self, key: Key, timeout: Optional[float] = None) -> bool: ...

# passo: "ctrl+a", pausa em segundos, ("mouse.click", 10, 20) ou funcao sem parametros
Step = Union[str, float, Tuple[Any, ...], Callable[[], Any]]

class Input:
    """Teclado e mouse de uma janela: alvo.mouse e alvo.keyboard."""

    # target: como no Overlay; sem target nem hwnd, o Windows inteiro
    def __init__(self, target: Optional[WindowTarget] = None, method: Optional[Method] = None, *,
                 hwnd: Optional[int] = None, partial: bool = False, child: bool = True) -> None: ...
    @property
    def mouse(self) -> Mouse: ...
    @property
    def keyboard(self) -> Keyboard: ...
    @property
    def hwnd(self) -> Optional[int]: ...
    @property
    def is_focused(self) -> bool: ...
    @property
    def client_size(self) -> Tuple[int, int]:
        """(largura, altura) da area cliente em pixels reais, como capture e Overlay.size.
        (0, 0) se minimizada."""
    @property
    def is_minimized(self) -> bool: ...
    @property
    def exists(self) -> bool:
        """A janela ainda existe? Nunca da erro (False sem alvo)."""
    def focus(self, timeout: float = 1.0) -> None: ...
    def fake_focus(self) -> None: ...
    def capture(self, region: Optional[Tuple[int, int, int, int]] = None,
                ) -> Optional[Tuple[int, int, bytearray]]:
        """Imagem da area cliente: (largura, altura, bytes BGRA de cima para baixo), pronta para
        numpy.frombuffer(dados, numpy.uint8).reshape(altura, largura, 4). region: (x, y, largura,
        altura), cortada para caber. Funciona atras de outras janelas; None se minimizada."""
    def sequence(self, steps: Sequence[Step], method: Optional[Method] = None) -> None: ...
    def repeat(self, step: Union[Step, List[Step]], times: Optional[int] = None,
               interval: float = 0.1, stop: Optional[Key] = None,
               method: Optional[Method] = None) -> int: ...
    def release_all(self) -> None: ...
    def __enter__(self) -> "Input": ...
    def __exit__(self, *args: Any) -> None: ...

# o Windows inteiro, sem janela alvo
mouse: Mouse
keyboard: Keyboard

# (hwnd, pid, classe, titulo); com parent, os controles dentro dele
def list_windows(parent: Optional[int] = None) -> List[Tuple[int, int, str, str]]: ...
def pid_by_name(name: str) -> Optional[int]: ...
def list_processes() -> List[Tuple[int, str]]: ...
# None = atras da camera
def world_to_screen(matrix: Sequence[float], pos: Tuple[float, float, float], width: float,
                    height: float, layout: Literal["column", "row"] = "column",
                    ) -> Optional[Tuple[float, float]]: ...
