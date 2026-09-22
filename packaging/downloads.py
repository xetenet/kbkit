import datetime, hashlib, json, os, sys

version, src_hash = sys.argv[1], sys.argv[2]
here = os.path.dirname(os.path.abspath(__file__))
dist = os.path.join(here, "dist", version)
sums = {}
for line in open(os.path.join(dist, "SHA256SUMS"), encoding="utf-8"):
    parts = line.split()
    if len(parts) == 2:
        sums[parts[1].lstrip("*")] = parts[0]
readme_hash = hashlib.sha256(open(os.path.join(here, "..", "README.md"), "rb").read()).hexdigest()
platforms = [
    ("Windows x86_64", f"kbkit-{version}-windows-x86_64.zip"),
    ("Linux x86_64", f"kbkit-{version}-linux-x86_64.tar.gz"),
    ("macOS arm64", f"kbkit-{version}-macos-arm64.dmg"),
]
rows = []
manifest = {
    "version": version,
    "built": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
    "source_manifest_sha256": src_hash,
    "readme_sha256": readme_hash,
    "artifacts": {},
}
for label, name in platforms:
    if name in sums:
        manifest["artifacts"][name] = sums[name]
        rows.append(f'<tr><td>{label}</td><td><a href="{name}">{name}</a></td><td><code>{sums[name]}</code></td></tr>')
    else:
        rows.append(f"<tr><td>{label}</td><td>{name}</td><td>not built on this machine; see RELEASE.md</td></tr>")
rows.append(f'<tr><td>README</td><td>README.md</td><td><code>{readme_hash}</code></td></tr>')
rows.append(f"<tr><td>Source manifest</td><td><code>kb manifest source --dir &lt;checkout&gt;</code></td><td><code>{src_hash}</code></td></tr>")
html = (
    '<!doctype html><html><head><meta charset="utf-8"><title>kbkit downloads</title>'
    "<style>:root{--bg:#fff;--fg:#111;--line:#ddd}@media(prefers-color-scheme:dark){:root:not([data-theme=light]){--bg:#111;--fg:#eee;--line:#333}}:root[data-theme=dark]{--bg:#111;--fg:#eee;--line:#333}"
    "body{font-family:system-ui,sans-serif;margin:0;padding:24px 16px;max-width:960px;background:var(--bg);color:var(--fg)}table{border-collapse:collapse;width:100%}td,th{text-align:left;padding:8px;border-bottom:1px solid var(--line);vertical-align:top;font-size:14px}code{font-size:12px;word-break:break-all}</style></head>"
    f"<body><h1>kbkit {version}</h1><p>Every artifact with its SHA-256. Verify before installing: <code>sha256sum &lt;file&gt;</code> on Linux and macOS, <code>Get-FileHash &lt;file&gt;</code> on Windows.</p>"
    f"<table><thead><tr><th>Target</th><th>File</th><th>SHA-256</th></tr></thead><tbody>{''.join(rows)}</tbody></table>"
    f"<p>Built {manifest['built']}. The source manifest hash is what <code>kb manifest source</code> prints over the checkout that built these.</p></body></html>"
)
open(os.path.join(dist, "downloads.html"), "w", encoding="utf-8", newline="\n").write(html)
open(os.path.join(dist, "RELEASE-MANIFEST.json"), "w", encoding="utf-8", newline="\n").write(json.dumps(manifest, indent=1) + "\n")
print(json.dumps(manifest, indent=1))
