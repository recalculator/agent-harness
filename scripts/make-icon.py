"""Generate the app icon (original pixel art) as a 1024px PNG without dependencies."""
import struct, sys, zlib

# 32x32 pixel map: a warm workbench with three little lamps (one per project slot).
P = {
    '.': None, 'b': (44, 36, 52), 'w': (247, 236, 214), 'o': (232, 160, 82), 'O': (196, 118, 54),
    'g': (108, 170, 120), 'y': (250, 210, 92), 'r': (214, 96, 84), 'u': (92, 140, 206), 'k': (70, 56, 72),
}
ART = [
 "................................",
 "..bbbbbbbbbbbbbbbbbbbbbbbbbbbb..",
 ".bwwwwwwwwwwwwwwwwwwwwwwwwwwwwb.",
 ".bwwwwwwwwwwwwwwwwwwwwwwwwwwwwb.",
 ".bwwwwwwwwwwwwwwwwwwwwwwwwwwwwb.",
 ".bwwwyyywwwwwwyyywwwwwwyyywwwwb.",
 ".bwwyyyyywwwwyyyyywwwwyyyyywwwb.",
 ".bwwwyyywwwwwwyyywwwwwwyyywwwwb.",
 ".bwwwwkwwwwwwwwkwwwwwwwwkwwwwwb.",
 ".bwwwwkwwwwwwwwkwwwwwwwwkwwwwwb.",
 ".bwwwwkwwwwwwwwkwwwwwwwwkwwwwwb.",
 ".bwwwwwwwwwwwwwwwwwwwwwwwwwwwwb.",
 ".bwwgggwwwwwwuuuwwwwwwrrrwwwwwb.",
 ".bwgggggwwwwuuuuuwwwwrrrrrwwwwb.",
 ".bwgwgwgwwwwuwuwuwwwwrwrwrwwwwb.",
 ".bwgggggwwwwuuuuuwwwwrrrrrwwwwb.",
 ".bwwgggwwwwwwuuuwwwwwwrrrwwwwwb.",
 ".bwggggggwwwuuuuuuwwwrrrrrrwwwb.",
 ".bwggggggwwwuuuuuuwwwrrrrrrwwwb.",
 ".bbbbbbbbbbbbbbbbbbbbbbbbbbbbbb.",
 ".boooooooooooooooooooooooooooob.",
 ".boooooooooooooooooooooooooooob.",
 ".bOOOOOOOOOOOOOOOOOOOOOOOOOOOOb.",
 ".bbbbbbbbbbbbbbbbbbbbbbbbbbbbbb.",
 "...bOOb..................bOOb...",
 "...bOOb..................bOOb...",
 "...bOOb..................bOOb...",
 "...bOOb..................bOOb...",
 "...bbbb..................bbbb...",
 "................................",
 "................................",
 "................................",
]
S = 1024
cell = S // 32
rows = []
for y in range(S):
    row = bytearray([0])
    line = ART[y // cell]
    for x in range(S):
        c = P[line[x // cell]]
        row += bytes((*c, 255)) if c else bytes((0, 0, 0, 0))
    rows.append(bytes(row))
raw = b''.join(rows)
def chunk(t, d):
    return struct.pack('>I', len(d)) + t + d + struct.pack('>I', zlib.crc32(t + d) & 0xffffffff)
png = b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', struct.pack('>IIBBBBB', S, S, 8, 6, 0, 0, 0)) + chunk(b'IDAT', zlib.compress(raw, 9)) + chunk(b'IEND', b'')
open(sys.argv[1], 'wb').write(png)
