"""Exercise the Windows CLI through the same subprocess pipes an agent uses."""
from contextlib import closing
import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory

from PIL import Image
import pypdfium2
from reportlab.pdfgen import canvas
from reportlab.pdfbase import pdfmetrics
from reportlab.pdfbase.ttfonts import TTFont


def check_cli(exe, root):
    def call(args, expected=0):
        result = subprocess.run(
            [exe, *args], cwd=root, env={**os.environ, "PAYMERGE_DATA_DIR": str(root / "cache")},
            capture_output=True, encoding="utf-8", timeout=60,
        )
        assert result.returncode == expected, (result.returncode, result.stdout, result.stderr)
        assert not (result.stdout if expected else result.stderr)
        return json.loads(result.stderr if expected else result.stdout)

    invoice = "测试 发票.pdf"
    pdf = canvas.Canvas(str(root / invoice))
    font = Path(__file__).resolve().parents[1] / "assets" / "NotoSansSC.ttf"
    pdfmetrics.registerFont(TTFont("invoice", str(font)))
    pdf.setFont("invoice", 14)
    pdf.drawString(30, 700, "发票号码：00001234")
    pdf.drawString(30, 650, "小写：12.30")
    pdf.showPage()
    pdf.showPage()
    pdf.save()
    Image.new("RGB", (24, 24), "red").save(root / "购买 图.png")
    Image.new("RGB", (24, 24), "blue").save(root / "支付 图.jpg")
    merge = ["merge", "--invoice", invoice, "--purchase", "购买 图.png", "--payment", "支付 图.jpg"]

    data = call(["inspect", "--invoice", invoice])
    assert data["number"] == {"status": "recognized", "values": "00001234"}
    assert data["amount"] == {"status": "recognized", "values": 1230}
    assert data["has_text"] and data["page_count"] == 2
    assert call(merge, 2)["error"]["code"] == "invalid_arguments"
    named = ["--output-dir", ".", "--name", "张三", "--group", "A组"]
    merged = call(merge + named)
    output = root / "张三_A组_12.30_1234.pdf"
    assert Path(merged["output"]) == output and merged["page_count"] == 2
    with closing(pypdfium2.PdfDocument(output)) as document:
        assert len(document) == 2
        page = document[len(document) - 1]
        image = page.render().to_pil().convert("RGB")
        left = image.getpixel((image.width // 4, image.height * 3 // 4))
        right = image.getpixel((image.width * 3 // 4, image.height * 3 // 4))
        assert left[0] > 240 and left[2] < 15 and right[2] > 240 and right[0] < 15

    explicit = ["--output", output.name]
    output.write_bytes(b"existing file")
    assert call(merge + explicit, 1)["error"]["code"] == "output_exists"
    assert output.read_bytes() == b"existing file"
    pdf = canvas.Canvas(str(root / invoice))
    pdf.showPage()
    pdf.save()
    manual = merge + explicit + ["--overwrite", "--number", "00001234", "--amount", "12.30"]
    assert call(manual, 1)["error"]["code"] == "review_required"
    assert output.read_bytes() == b"existing file"
    assert call(manual + ["--confirm"])["page_count"] == 1
    with closing(pypdfium2.PdfDocument(output)) as document:
        assert len(document) == 1


if __name__ == "__main__":
    with TemporaryDirectory() as directory:
        check_cli(Path(sys.argv[1]).resolve(strict=True), Path(directory))
    print("CLI subprocess checks passed")
