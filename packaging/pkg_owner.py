import hashlib, re, struct, sys, zlib

src, dst = sys.argv[1], sys.argv[2]
data = open(src, "rb").read()
magic, hsize, version, clen, ulen, alg = struct.unpack(">4sHHQQI", data[:28])
if magic != b"xar!" or alg != 1:
    sys.exit("not an unsigned xar archive with sha1 checksums")
toc = zlib.decompress(data[hsize:hsize + clen])
if len(toc) != ulen:
    sys.exit("table of contents length mismatch")
if b"<signature" in toc:
    sys.exit("archive is already signed; normalise before signing")
toc = re.sub(rb"<user>[^<]*</user>", b"<user>root</user>", toc)
toc = re.sub(rb"<group>[^<]*</group>", b"<group>wheel</group>", toc)
toc = re.sub(rb"<uid>[^<]*</uid>", b"<uid>0</uid>", toc)
toc = re.sub(rb"<gid>[^<]*</gid>", b"<gid>0</gid>", toc)
m = re.search(rb"<checksum style=\"sha1\">\s*<offset>(\d+)</offset>\s*<size>(\d+)</size>", toc)
if not m or int(m.group(2)) != 20:
    sys.exit("no 20-byte sha1 checksum entry in the table of contents")
offset = int(m.group(1))
ctoc = zlib.compress(toc, 9)
heap = bytearray(data[hsize + clen:])
heap[offset:offset + 20] = hashlib.sha1(ctoc).digest()
header = struct.pack(">4sHHQQI", magic, hsize, version, len(ctoc), len(toc), alg) + data[28:hsize]
open(dst, "wb").write(header + ctoc + bytes(heap))
print("owners set to root:wheel in", dst)
