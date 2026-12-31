"""Keep Noto Sans SC's full character coverage at the one weight used by the UI."""
from hashlib import sha256
from io import BytesIO
from pathlib import Path

from fontTools import subset
from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont


def common(codepoint):
    # Load less frequent Han characters only when they occur in a person's or seller's name.
    if not 0x3400 <= codepoint <= 0x9FFF:
        return True
    try:
        chr(codepoint).encode("gb2312")
        return True
    except UnicodeEncodeError:
        return False


def build_part(source, codes, family, output):
    font = TTFont(source, recalcTimestamp=False)
    options = subset.Options()
    options.hinting = False
    options.layout_features = ["kern", "liga", "mark", "mkmk", "ccmp"]
    options.drop_tables += ["vhea", "vmtx", "BASE", "STAT"]
    subsetter = subset.Subsetter(options=options)
    subsetter.populate(unicodes=codes)
    subsetter.subset(font)
    names = font["name"]
    for name_id in (1, 3, 4, 6, 16):
        names.removeNames(nameID=name_id)
        names.setName(family.replace(" ", "") if name_id == 6 else family, name_id, 3, 1, 0x409)
    font.save(output)
    if TTFont(output).getBestCmap().keys() != codes:
        raise RuntimeError(f"Unexpected character coverage in {output}")
    print(f"{family}: {len(codes)} codepoints, SHA256 {sha256(output.read_bytes()).hexdigest()}")


root = Path(__file__).resolve().parents[1]
destination = root / ".cache/bundle"
destination.mkdir(parents=True, exist_ok=True)
original = TTFont(root / "assets/NotoSansSC.ttf", recalcTimestamp=False)
all_codes = set(original.getBestCmap())
instantiateVariableFont(original, {"wght": 400}, inplace=True, updateFontNames=True)
regular = BytesIO()
original.save(regular)
primary = {code for code in all_codes if common(code)}
build_part(regular, primary, "PayMerge Sans", destination / "font.ttf")
build_part(regular, all_codes - primary, "PayMerge Han", destination / "han.ttf")
