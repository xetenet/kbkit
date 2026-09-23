import base64, hashlib, io, os, re, sys, tarfile, zipfile

version = sys.argv[1]
here = os.path.dirname(os.path.abspath(__file__))
dist = os.path.join(here, "dist", version)
out = os.path.join(dist, "wheels")
os.makedirs(out, exist_ok=True)
name = "xete_kbkit"

def glibc_floor(binary):
    found = [tuple(int(x) for x in m.split(b".")) for m in re.findall(rb"GLIBC_(2\.\d+(?:\.\d+)?)", binary)]
    if not found:
        sys.exit("the Linux binary names no GLIBC symbol version")
    top = max(found)
    return f"{top[0]}_{top[1]}"

def binaries():
    with zipfile.ZipFile(os.path.join(dist, f"kbkit-{version}-windows-x86_64.zip")) as z:
        win = z.read("kb.exe")
    with tarfile.open(os.path.join(dist, f"kbkit-{version}-linux-x86_64.tar.gz")) as t:
        lin = t.extractfile("kb").read()
    mac_path = os.path.join(dist, "kb-macos-arm64")
    if not os.path.exists(mac_path):
        sys.exit(f"{mac_path} is missing: copy it back from the Mac after release-macos.sh")
    mac = open(mac_path, "rb").read()
    glibc = glibc_floor(lin)
    return glibc, [
        ("win_amd64", win, ".exe"),
        (f"manylinux_{glibc}_x86_64", lin, ""),
        ("macosx_11_0_arm64", mac, ""),
    ]

def record_line(path, data):
    digest = base64.urlsafe_b64encode(hashlib.sha256(data).digest()).rstrip(b"=").decode()
    return f"{path},sha256={digest},{len(data)}"


summary = "A project record and its controls for AI coding sessions, with a local search index and read-only MCP tools, in one binary."

def long_description(glibc):
    return f"""# xete-kbkit

`kb`, the kbkit binary, packaged for pip and uv.

```
uvx xete-kbkit setup
uv tool install xete-kbkit
```

kbkit lays down a project record for AI coding sessions, installs its controls, and proves each one by driving it to fail and to pass before it reports success. It also indexes a folder for local search and serves read-only tools over MCP and HTTP.

Wheels: Windows x86-64, macOS 11 or later on Apple silicon, and Linux x86-64 with glibc {glibc} or later (Ubuntu 24.04, Debian 13, Fedora 40, and newer).

Source, documentation, and the signed macOS installer: https://github.com/xetenet/kbkit. Each wheel carries the same binary as release v{version}; the macOS one is signed with the XETENET LLC Developer ID. MIT licensed.
"""

def build(tag, binary, ext, long):
    fname = f"{name}-{version}-py3-none-{tag}.whl"
    info = f"{name}-{version}.dist-info"
    data = f"{name}-{version}.data/scripts"
    files = [
        (f"{data}/kb{ext}", binary, 0o755),
        (f"{data}/xete-kbkit{ext}", binary, 0o755),
        (f"{info}/METADATA", (f"Metadata-Version: 2.1\nName: xete-kbkit\nVersion: {version}\nSummary: {summary}\nHome-page: https://github.com/xetenet/kbkit\nAuthor: XETENET LLC\nLicense: MIT\nRequires-Python: >=3.8\nClassifier: License :: OSI Approved :: MIT License\nClassifier: Environment :: Console\nProject-URL: Source, https://github.com/xetenet/kbkit\nDescription-Content-Type: text/markdown\n\n" + long).encode(), 0o644),
        (f"{info}/WHEEL", f"Wheel-Version: 1.0\nGenerator: kbkit packaging/wheels.py\nRoot-Is-Purelib: false\nTag: py3-none-{tag}\n".encode(), 0o644),
        (f"{info}/LICENSE", open(os.path.join(here, "..", "LICENSE"), "rb").read(), 0o644),
    ]
    rec = [record_line(p, d) for p, d, _ in files] + [f"{info}/RECORD,,"]
    files.append((f"{info}/RECORD", ("\n".join(rec) + "\n").encode(), 0o644))
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as z:
        for p, d, mode in files:
            zi = zipfile.ZipInfo(p, date_time=(2020, 1, 1, 0, 0, 0))
            zi.external_attr = (0o100000 | mode) << 16
            zi.compress_type = zipfile.ZIP_DEFLATED
            z.writestr(zi, d)
    path = os.path.join(out, fname)
    open(path, "wb").write(buf.getvalue())
    return fname, hashlib.sha256(buf.getvalue()).hexdigest()

glibc, wheels = binaries()
long = long_description(glibc.replace("_", "."))
for tag, binary, ext in wheels:
    fname, digest = build(tag, binary, ext, long)
    print(f"{digest}  {fname}")
