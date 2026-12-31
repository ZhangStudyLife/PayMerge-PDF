//! Separable Lanczos3. Accumulate only the active destination rows so neither
//! extreme aspect ratios nor high source resolutions require a float image.
use crate::Result;
use image::RgbImage;
use std::{collections::VecDeque, f32::consts::PI};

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

pub(super) fn resize(
    (input_w, input_h): (u32, u32),
    (width, height): (u32, u32),
    read: &mut dyn FnMut(&mut [u8]) -> Result<()>,
) -> Result<RgbImage> {
    let stride = 3 * input_w as usize;
    let mut output = RgbImage::new(width, height);
    if (input_w, input_h) == (width, height) {
        for row in output.chunks_exact_mut(stride) {
            read(row)?;
        }
        return Ok(output);
    }
    let horizontal: Vec<_> = weights(input_w, width).collect();
    let mut vertical = weights(input_h, height).peekable();
    let mut active = VecDeque::new();
    let mut free = Vec::new();
    let mut source = vec![0; stride];
    let mut output_rows = output.rows_mut();
    for y in 0..input_h as usize {
        read(&mut source)?;
        // Each source row contributes to a small, sliding window of output rows.
        while let Some((_, taps)) = vertical.next_if(|(start, _)| *start == y) {
            let values = free.pop().unwrap_or_else(|| vec![0.0f32; stride]);
            active.push_back((taps.into_iter(), values));
        }
        for (taps, row) in &mut active {
            let weight = taps.next().unwrap();
            for (acc, &value) in row.iter_mut().zip(&source) {
                *acc += f32::from(value) * weight;
            }
        }
        while let Some((_, mut row)) = active.pop_front_if(|(taps, _)| taps.len() == 0) {
            let out = output_rows.next().unwrap();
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
            row.fill(0.0);
            free.push(row);
        }
    }
    debug_assert!(output_rows.next().is_none());
    Ok(output)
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
            let mut rows = source.chunks_exact(source.width() as usize * 3);
            let result = resize(source.dimensions(), (width, height), &mut |buf| {
                buf.copy_from_slice(rows.next().unwrap());
                Ok(())
            })
            .unwrap();
            assert!(rows.next().is_none());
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
