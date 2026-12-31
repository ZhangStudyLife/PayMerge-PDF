//! Image-only PDF 1.4. Write each RGB image immediately so earlier pages
//! retain just their object offsets, never full-size, uncompressed bitmaps.
use super::{HEIGHT, Rect, WIDTH};
use flate2::{Compression, write::ZlibEncoder};
use std::{
    fs::File,
    io::{self, BufWriter, Seek, Write},
};

const A4_WIDTH: f64 = 210.0 * 72.0 / 25.4;
const A4_HEIGHT: f64 = 297.0 * 72.0 / 25.4;

pub(super) struct Output<'a> {
    file: BufWriter<&'a mut File>,
    offsets: Vec<u64>,
    pages: Vec<usize>,
    images: Vec<usize>,
    commands: Vec<u8>,
}

impl<'a> Output<'a> {
    pub fn new(file: &'a mut File) -> io::Result<Self> {
        let mut file = BufWriter::new(file);
        file.write_all(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n")?;
        Ok(Self {
            file,
            offsets: vec![0], // Reserve object 1 for the page tree.
            pages: Vec::new(),
            images: Vec::new(),
            commands: Vec::new(),
        })
    }

    fn object(&mut self) -> io::Result<usize> {
        self.offsets.push(self.file.stream_position()?);
        let id = self.offsets.len();
        writeln!(self.file, "{id} 0 obj")?;
        Ok(id)
    }

    pub fn image(&mut self, rect: Rect, rgb: &[u8]) -> io::Result<()> {
        let id = self.object()?;
        let Rect {
            x,
            y,
            width,
            height,
        } = rect;
        // /Length is an indirect object, so even incompressible images stream
        // to disk without buffering a second copy to determine their size.
        writeln!(
            self.file,
            "<< /Type /XObject /Subtype /Image /Width {width} /Height {height} \
            /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /FlateDecode \
            /Length {} 0 R >>\nstream",
            id + 1
        )?;
        let length = {
            let mut zlib = ZlibEncoder::new(&mut self.file, Compression::default());
            let stride = rgb.len() / height as usize;
            let row_bytes = width as usize * 3;
            if stride == row_bytes {
                zlib.write_all(rgb)?;
            } else {
                // PDFium aligns RGB rows to four bytes. PDF image streams do not.
                for row in rgb.chunks_exact(stride) {
                    zlib.write_all(&row[..row_bytes])?;
                }
            }
            zlib.try_finish()?;
            zlib.total_out()
        };
        writeln!(self.file, "\nendstream\nendobj")?;
        self.object()?;
        writeln!(self.file, "{length}\nendobj")?;
        self.images.push(id);
        let sx = A4_WIDTH / f64::from(WIDTH);
        let sy = A4_HEIGHT / f64::from(HEIGHT);
        writeln!(
            self.commands,
            "q {:.5} 0 0 {:.5} {:.5} {:.5} cm /I{id} Do Q",
            f64::from(width) * sx,
            f64::from(height) * sy,
            f64::from(x) * sx,
            f64::from(HEIGHT - y - height) * sy
        )
    }

    pub fn end_page(&mut self) -> io::Result<()> {
        let content = self.object()?;
        writeln!(self.file, "<< /Length {} >>\nstream", self.commands.len())?;
        self.file.write_all(&self.commands)?;
        writeln!(self.file, "\nendstream\nendobj")?;
        self.commands.clear();
        let page = self.object()?;
        self.pages.push(page);
        write!(
            self.file,
            "<< /Type /Page /Parent 1 0 R /MediaBox [0 0 {A4_WIDTH:.5} {A4_HEIGHT:.5}] \
            /Contents {content} 0 R /Resources << /XObject <<"
        )?;
        for image in self.images.drain(..) {
            write!(self.file, " /I{image} {image} 0 R")?;
        }
        writeln!(self.file, " >> >> >>\nendobj")
    }

    pub fn finish(mut self) -> io::Result<usize> {
        let catalog = self.object()?;
        writeln!(self.file, "<< /Type /Catalog /Pages 1 0 R >>\nendobj")?;
        self.offsets[0] = self.file.stream_position()?;
        write!(
            self.file,
            "1 0 obj\n<< /Type /Pages /Count {} /Kids [",
            self.pages.len()
        )?;
        for page in &self.pages {
            write!(self.file, " {page} 0 R")?;
        }
        writeln!(self.file, " ] >>\nendobj")?;
        let xref = self.file.stream_position()?;
        if xref > 9_999_999_999 {
            return Err(io::Error::other("输出文件过大，超出 PDF 交叉引用表范围"));
        }
        let size = self.offsets.len() + 1;
        writeln!(self.file, "xref\n0 {size}\n0000000000 65535 f ")?;
        for offset in self.offsets {
            writeln!(self.file, "{offset:010} 00000 n ")?;
        }
        writeln!(
            self.file,
            "trailer\n<< /Size {size} /Root {catalog} 0 R >>\nstartxref\n{xref}\n%%EOF"
        )?;
        self.file.flush()?;
        Ok(self.pages.len())
    }
}
