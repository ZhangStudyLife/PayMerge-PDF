//! Separable Lanczos3. Keep just one vertically filtered row of floats, even
//! for panoramic receipts, instead of an input_width × output_height buffer.
use image::RgbImage;
use std::f32::consts::PI;

fn weights(input: u32, output: u32) -> impl Iterator<Item = (usize, Vec<f32>)> {
    let step = input as f32 / output as f32;
    let scale = step.max(1.0);
    (0..output).map(move |i| {
        let center = (i as f32 + 0.5) * step;
        let start = (center - 3.0 * scale).max(0.0) as usize;
        let end = (center + 3.0 * scale).ceil().min(input as f32) as usize;
        let mut kernel: Vec<_> = (start..end)
            .map(|p| {
                let x = (p as f32 - (center - 0.5)) / scale;
                if x.abs() >= 3.0 {
                    0.0
                } else if x == 0.0 {
                    1.0
                } else {
                    let a = PI * x;
                    let b = PI * (x / 3.0);
                    (a.sin() / a) * (b.sin() / b)
                }
            })
            .collect();
        let sum = kernel.iter().sum::<f32>();
        for weight in &mut kernel {
            *weight /= sum;
        }
        (start, kernel)
    })
}

pub(super) fn resize(image: RgbImage, width: u32, height: u32) -> RgbImage {
    if image.dimensions() == (width, height) {
        return image;
    }
    let horizontal: Vec<_> = weights(image.width(), width).collect();
    let vertical = weights(image.height(), height);
    let stride = 3 * image.width() as usize;
    let mut row = vec![0.0_f32; stride];
    let mut output = RgbImage::new(width, height);
    for ((y, weights), out) in vertical.zip(output.rows_mut()) {
        row.fill(0.0);
        for (src, weight) in image.as_raw()[y * stride..]
            .chunks_exact(stride)
            .zip(weights)
        {
            for (acc, &value) in row.iter_mut().zip(src) {
                *acc += f32::from(value) * weight;
            }
        }
        let colors = row.as_chunks::<3>().0;
        for ((x, weights), pixel) in horizontal.iter().zip(out) {
            let mut rgb = [0.0; 3];
            for (src, &weight) in colors[*x..].iter().zip(weights) {
                for channel in 0..3 {
                    rgb[channel] += src[channel] * weight;
                }
            }
            pixel.0 = rgb.map(|value| (value + 0.5) as u8);
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{
        Rgb,
        imageops::{self, FilterType},
    };

    #[test]
    fn row_filter_matches_lanczos3_on_odd_and_single_pixel_edges() {
        let source = RgbImage::from_fn(73, 91, |x, y| {
            Rgb([(x * y) as u8, (x * 17) as u8, ((x + y) % 2 * 255) as u8])
        });
        for (width, height) in [(1, 1), (1, 83), (21, 7), (73, 91), (103, 100)] {
            let expected = imageops::resize(&source, width, height, FilterType::Lanczos3);
            let result = resize(source.clone(), width, height);
            assert_eq!(result.dimensions(), expected.dimensions());
            assert!(
                result
                    .iter()
                    .zip(expected.iter())
                    .all(|(a, b)| a.abs_diff(*b) <= 1)
            );
        }
    }
}
