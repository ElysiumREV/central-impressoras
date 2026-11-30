//! Gravação das imagens digitalizadas em PDF, JPEG ou PNG.

use std::io::Write;

use super::{ColorMode, ScannedImage};

/// Qualidade JPEG usada também dentro do PDF. 85 mantém texto nítido com
/// arquivos pequenos.
const JPEG_QUALITY: u8 = 85;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Pdf,
    Jpeg,
    Png,
}

impl ExportFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Pdf => "pdf",
            Self::Jpeg => "jpg",
            Self::Png => "png",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Pdf => "PDF",
            Self::Jpeg => "JPEG",
            Self::Png => "PNG",
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    #[error("a imagem é grande demais para JPEG (máximo 65535 pixels por lado)")]
    TooLarge,
    #[error("nenhuma página para salvar")]
    Empty,
    #[error("falha ao gerar a imagem: {0}")]
    Encoding(String),
}

/// Gera o arquivo inteiro na memória.
///
/// PDF aceita várias páginas; JPEG e PNG usam só a primeira.
pub fn encode(pages: &[ScannedImage], format: ExportFormat) -> Result<Vec<u8>, ExportError> {
    let first = pages.first().ok_or(ExportError::Empty)?;
    match format {
        ExportFormat::Pdf => encode_pdf(pages),
        ExportFormat::Jpeg => encode_jpeg(first),
        ExportFormat::Png => encode_png(first),
    }
}

pub fn encode_jpeg(image: &ScannedImage) -> Result<Vec<u8>, ExportError> {
    let width = u16::try_from(image.width).map_err(|_| ExportError::TooLarge)?;
    let height = u16::try_from(image.height).map_err(|_| ExportError::TooLarge)?;
    let color = match image.mode {
        ColorMode::Color => jpeg_encoder::ColorType::Rgb,
        ColorMode::Gray => jpeg_encoder::ColorType::Luma,
    };

    let mut out = Vec::new();
    let mut encoder = jpeg_encoder::Encoder::new(&mut out, JPEG_QUALITY);
    if let Ok(dpi) = u16::try_from(image.resolution) {
        encoder.set_density(jpeg_encoder::PixelDensity::dpi(dpi));
    }
    encoder
        .encode(&image.pixels, width, height, color)
        .map_err(|e| ExportError::Encoding(e.to_string()))?;
    Ok(out)
}

pub fn encode_png(image: &ScannedImage) -> Result<Vec<u8>, ExportError> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, image.width, image.height);
        encoder.set_color(match image.mode {
            ColorMode::Color => png::ColorType::Rgb,
            ColorMode::Gray => png::ColorType::Grayscale,
        });
        encoder.set_depth(png::BitDepth::Eight);
        // PNG guarda densidade em pixels por metro.
        let ppm = (f64::from(image.resolution) / 0.0254).round() as u32;
        encoder.set_pixel_dims(Some(png::PixelDimensions {
            xppu: ppm,
            yppu: ppm,
            unit: png::Unit::Meter,
        }));
        let mut writer = encoder
            .write_header()
            .map_err(|e| ExportError::Encoding(e.to_string()))?;
        writer
            .write_image_data(&image.pixels)
            .map_err(|e| ExportError::Encoding(e.to_string()))?;
    }
    Ok(out)
}

/// Cópia reduzida para pré-visualização, com o lado maior até `max_side`.
/// Usa média de blocos de pixels, o que evita serrilhado em texto.
pub fn thumbnail(image: &ScannedImage, max_side: u32) -> ScannedImage {
    let longest = image.width.max(image.height).max(1);
    let factor = longest.div_ceil(max_side.max(1)).max(1) as usize;
    if factor == 1 {
        return image.clone();
    }

    let channels = image.mode.channels();
    let (src_w, src_h) = (image.width as usize, image.height as usize);
    let (dst_w, dst_h) = (src_w / factor, src_h / factor);
    let mut pixels = Vec::with_capacity(dst_w * dst_h * channels);
    let mut sums = vec![0u32; channels];
    for y in 0..dst_h {
        for x in 0..dst_w {
            sums.fill(0);
            for dy in 0..factor {
                let row = (y * factor + dy) * src_w;
                for dx in 0..factor {
                    let at = (row + x * factor + dx) * channels;
                    for (sum, value) in sums.iter_mut().zip(&image.pixels[at..at + channels]) {
                        *sum += u32::from(*value);
                    }
                }
            }
            let area = (factor * factor) as u32;
            pixels.extend(sums.iter().map(|sum| (sum / area) as u8));
        }
    }

    ScannedImage {
        width: dst_w as u32,
        height: dst_h as u32,
        mode: image.mode,
        resolution: (image.resolution as usize / factor).max(1) as u32,
        pixels,
    }
}

/// PDF mínimo: cada página é uma imagem JPEG do tamanho físico digitalizado.
pub fn encode_pdf(pages: &[ScannedImage]) -> Result<Vec<u8>, ExportError> {
    if pages.is_empty() {
        return Err(ExportError::Empty);
    }

    let mut pdf = PdfWriter::default();
    // Objetos 1 e 2 são o catálogo e a árvore de páginas; cada página usa
    // três objetos: página, imagem e conteúdo.
    let page_ids: Vec<usize> = (0..pages.len()).map(|i| 3 + i * 3).collect();

    pdf.object(1, b"<< /Type /Catalog /Pages 2 0 R >>");
    let kids: Vec<String> = page_ids.iter().map(|id| format!("{id} 0 R")).collect();
    pdf.object(
        2,
        format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            kids.join(" "),
            pages.len()
        )
        .as_bytes(),
    );

    for (image, &page_id) in pages.iter().zip(&page_ids) {
        let image_id = page_id + 1;
        let content_id = page_id + 2;

        // Tamanho da página em pontos (1/72 de polegada).
        let dpi = f64::from(image.resolution.max(1));
        let width_pt = f64::from(image.width) * 72.0 / dpi;
        let height_pt = f64::from(image.height) * 72.0 / dpi;

        pdf.object(
            page_id,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {width_pt:.2} {height_pt:.2}] \
                 /Resources << /XObject << /Im0 {image_id} 0 R >> >> /Contents {content_id} 0 R >>"
            )
            .as_bytes(),
        );

        let jpeg = encode_jpeg(image)?;
        let color_space = match image.mode {
            ColorMode::Color => "/DeviceRGB",
            ColorMode::Gray => "/DeviceGray",
        };
        pdf.stream(
            image_id,
            &format!(
                "/Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace {color_space} \
                 /BitsPerComponent 8 /Filter /DCTDecode",
                image.width, image.height
            ),
            &jpeg,
        );

        let content = format!("q {width_pt:.2} 0 0 {height_pt:.2} 0 0 cm /Im0 Do Q");
        pdf.stream(content_id, "", content.as_bytes());
    }

    Ok(pdf.finish(1))
}

/// Escreve objetos PDF numerados e monta a tabela de referências no final.
#[derive(Default)]
struct PdfWriter {
    out: Vec<u8>,
    /// Posição em bytes de cada objeto, indexada pelo número do objeto.
    offsets: Vec<usize>,
}

impl PdfWriter {
    fn start(&mut self, id: usize) {
        if self.out.is_empty() {
            // O comentário binário avisa leitores de que o arquivo tem bytes não-ASCII.
            self.out.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");
        }
        if self.offsets.len() <= id {
            self.offsets.resize(id + 1, 0);
        }
        self.offsets[id] = self.out.len();
        let _ = writeln!(self.out, "{id} 0 obj");
    }

    fn object(&mut self, id: usize, body: &[u8]) {
        self.start(id);
        self.out.extend_from_slice(body);
        self.out.extend_from_slice(b"\nendobj\n");
    }

    fn stream(&mut self, id: usize, dict: &str, data: &[u8]) {
        self.start(id);
        let _ = write!(self.out, "<< {dict} /Length {} >>\nstream\n", data.len());
        self.out.extend_from_slice(data);
        self.out.extend_from_slice(b"\nendstream\nendobj\n");
    }

    fn finish(mut self, root: usize) -> Vec<u8> {
        let xref_at = self.out.len();
        let count = self.offsets.len();
        let _ = write!(self.out, "xref\n0 {count}\n0000000000 65535 f \n");
        for offset in &self.offsets[1..] {
            let _ = writeln!(self.out, "{offset:010} 00000 n ");
        }
        let _ = write!(
            self.out,
            "trailer\n<< /Size {count} /Root {root} 0 R >>\nstartxref\n{xref_at}\n%%EOF\n"
        );
        self.out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(mode: ColorMode) -> ScannedImage {
        let (width, height) = (16, 8);
        ScannedImage {
            width,
            height,
            mode,
            resolution: 100,
            pixels: (0..width * height * mode.channels() as u32)
                .map(|i| (i % 251) as u8)
                .collect(),
        }
    }

    #[test]
    fn gera_jpeg_e_png_validos() {
        for mode in [ColorMode::Color, ColorMode::Gray] {
            let jpeg = encode(&[sample(mode)], ExportFormat::Jpeg).unwrap();
            assert_eq!(&jpeg[..2], b"\xFF\xD8");
            let png = encode(&[sample(mode)], ExportFormat::Png).unwrap();
            assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        }
    }

    #[test]
    fn pdf_tem_xref_coerente() {
        let pages = [sample(ColorMode::Color), sample(ColorMode::Gray)];
        let pdf = encode(&pages, ExportFormat::Pdf).unwrap();
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.starts_with("%PDF-1.4"));
        assert!(text.contains("/Count 2"));

        // Cada entrada da tabela xref precisa apontar para "N 0 obj".
        let xref_at: usize = text
            .rsplit("startxref\n")
            .next()
            .unwrap()
            .lines()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        let table = &text[xref_at..];
        for (id, line) in table
            .lines()
            .skip(3)
            .take_while(|l| l.ends_with(" n "))
            .enumerate()
        {
            let offset: usize = line[..10].parse().unwrap();
            let expected = format!("{} 0 obj", id + 1);
            assert!(
                text[offset..].starts_with(&expected),
                "objeto {} fora do lugar",
                id + 1
            );
        }
    }

    #[test]
    fn miniatura_reduz_mantendo_proporcao() {
        let image = sample(ColorMode::Color); // 16 x 8
        let thumb = thumbnail(&image, 4);
        assert_eq!((thumb.width, thumb.height), (4, 2));
        assert_eq!(thumb.pixels.len(), 4 * 2 * 3);
        assert_eq!(thumb.resolution, 25);
        assert_eq!(thumbnail(&image, 100), image);
    }

    #[test]
    fn sem_paginas_e_erro() {
        assert!(matches!(
            encode(&[], ExportFormat::Pdf),
            Err(ExportError::Empty)
        ));
    }
}
