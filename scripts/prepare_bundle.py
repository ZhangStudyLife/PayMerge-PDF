"""Build compressed, embedded resources; no runtime files are shipped next to the EXE."""
import hashlib
import json
import lzma
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile


def pack(name, content):
    # The normal CI sequence prepares the same resources three times.
    target = destination / (name + '.lzma')
    if target.is_file():
        try:
            if lzma.decompress(target.read_bytes(), format=lzma.FORMAT_ALONE, memlimit=5 << 20) == content:
                return
        except lzma.LZMAError:
            pass
    dictionary = (4 if name == 'han' else 1) << 20
    compressed = lzma.compress(content, format=lzma.FORMAT_ALONE, filters=[
        {'id': lzma.FILTER_LZMA1, 'dict_size': dictionary, 'preset': 6},
    ])
    # Fill in the standard .lzma length field so the reader can allocate exactly once.
    target.write_bytes(compressed[:5] + len(content).to_bytes(8, 'little') + compressed[13:])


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
    notices = []
    for source in sorted((package / 'licenses').rglob('*')):
        if source.is_file():
            raw = source.read_bytes()
            try:
                text = raw.decode('utf-8')
            except UnicodeDecodeError:
                # A bundled upstream notice uses a legacy Western copyright character.
                text = raw.decode('cp1252')
            notices.append('\n' + '=' * 72 + '\n' + source.relative_to(package / 'licenses').as_posix() + '\n' + '=' * 72 + '\n' + text)
    files = {
        'pdfium': (ROOT / '.tools/pdfium-win/bin/pdfium.dll').read_bytes(),
        'font': (destination / 'font.ttf').read_bytes(),
        'han': (destination / 'han.ttf').read_bytes(),
        'notices': '\n'.join(notices).encode('utf-8'),
    }
    for name, content in files.items():
        pack(name, content)
    digest = hashlib.sha256(files['pdfium']).hexdigest() + '\n'
    digest_file = destination / 'pdfium.sha256'
    if not digest_file.exists() or digest_file.read_text() != digest:
        digest_file.write_text(digest)
print('Embedded PDFium, font and third-party notices prepared')
