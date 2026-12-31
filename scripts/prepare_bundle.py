"""Build compressed, embedded resources; no runtime files are shipped next to the EXE."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile


def pack(name, content):
    # Keep the decompressor's history small on the startup path.
    target = destination / (name + '.zst')
    if cache_current and target.is_file():
        stored = subprocess.run([zstd, '-qdc', '--memory=4MB', str(target)], capture_output=True)
        if stored.returncode == 0 and stored.stdout == content:
            return
    log = 22 if name == 'han' else 20
    subprocess.run([zstd, '-q', '-19', '--single-thread', '--zstd=wlog=' + str(log),
                    '--stream-size=' + str(len(content)), '-f', '-o', str(target)],
                   input=content, check=True)


def window_icon():
    # The PE resource already carries the whole ICO. Reuse just its 128 px PNG
    # for the window and the 30 pt in-app seal, without another ICO/BMP decoder.
    ico = (ROOT / 'source/icon.ico').read_bytes()
    count, = struct.unpack_from('<H', ico, 4)
    for i in range(count):
        width, height, size, offset = struct.unpack_from('<BB6xII', ico, 6 + i * 16)
        if width == height == 128 and ico[offset:offset + 8] == b'\x89PNG\r\n\x1a\n':
            return ico[offset:offset + size]
    raise RuntimeError('Expected a 128 px PNG in source/icon.ico')


ROOT = Path(__file__).resolve().parents[1]
destination = ROOT / '.cache/bundle'
destination.mkdir(parents=True, exist_ok=True)
zstd = os.environ['PAYMERGE_ZSTD']
stamp = destination / 'pack.sha256'
recipe = hashlib.sha256(Path(__file__).read_bytes() + os.environ['PAYMERGE_ZSTD_VERSION'].encode()).hexdigest()
cache_current = stamp.is_file() and stamp.read_text() == recipe
ink = json.loads((ROOT / 'assets/ink-font-source.json').read_text(encoding='utf-8'))
if hashlib.sha256((ROOT / 'assets/PayMergeInk.ttf').read_bytes()).hexdigest() != ink['output_sha256']:
    raise RuntimeError('PayMerge Ink does not match its recorded digest')
logo = window_icon()
target = destination / 'logo.png'
if not target.exists() or target.read_bytes() != logo:
    target.write_bytes(logo)
with tempfile.TemporaryDirectory(prefix='embedded-licenses-', dir=ROOT / '.tmp') as directory:
    package = Path(directory)
    subprocess.run(['python3', str(ROOT / 'scripts/package_licenses.py'), str(package)], check=True)
    shutil.copyfile(ROOT / 'LICENSE', package / 'licenses' / 'PayMerge-PDF-MIT.txt')
    for source in sorted((ROOT / 'assets').glob('OFL-*.txt')):
        shutil.copyfile(source, package / 'licenses' / source.name)
    # Attribute every original file, grouping only identical notice text.
    sources = {}
    for source in sorted((package / 'licenses').rglob('*')):
        if source.is_file():
            raw = source.read_bytes()
            try:
                text = raw.decode('utf-8')
            except UnicodeDecodeError:
                # A bundled upstream notice uses a legacy Western copyright character.
                text = raw.decode('cp1252')
            sources.setdefault(text, []).append(source.relative_to(package / 'licenses').as_posix())
    rule = '\n' + '=' * 72 + '\n'
    notices = [rule + '\n'.join(paths) + rule + text for text, paths in sources.items()]
    files = {
        'pdfium': (ROOT / '.tools/pdfium-win/bin/pdfium.dll').read_bytes(),
        'font': (destination / 'font.ttf').read_bytes(),
        'han': (destination / 'han.ttf').read_bytes(),
        'notices': '\n'.join(notices).encode('utf-8'),
    }
    for name, content in files.items():
        pack(name, content)
    if not cache_current:
        stamp.write_text(recipe)
    digest = hashlib.sha256(files['pdfium']).hexdigest() + '\n'
    digest_file = destination / 'pdfium.sha256'
    if not digest_file.exists() or digest_file.read_text() != digest:
        digest_file.write_text(digest)
print('Embedded PDFium, font and third-party notices prepared')
