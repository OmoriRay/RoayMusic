//! Peak-hold time/frequency raster. Pairwise compaction keeps even unindexed streams bounded.
use image::{Rgb, RgbImage};

const LEFT: usize = 134;
const TOP: usize = 78;
const WIDTH: usize = 2180;
const HEIGHT: usize = 1128;
const BAR: usize = LEFT + WIDTH + 38;
const INK: Rgb<u8> = Rgb([198, 209, 222]);

pub struct Raster {
    columns: Vec<Vec<f32>>,
    frames: usize,
    stride: usize,
}

impl Raster {
    pub fn new() -> Self {
        Self {
            columns: Vec::new(),
            frames: 0,
            stride: 1,
        }
    }

    pub fn push(&mut self, power: &[f32]) {
        if self.frames == WIDTH * 2 * self.stride {
            for x in 0..WIDTH {
                for y in 0..HEIGHT {
                    self.columns[x][y] = self.columns[x * 2][y].max(self.columns[x * 2 + 1][y]);
                }
            }
            self.columns.truncate(WIDTH);
            self.stride *= 2;
        }
        let x = self.frames / self.stride;
        if x == self.columns.len() {
            self.columns.push(vec![0.; HEIGHT]);
        }
        let col = &mut self.columns[x];
        for (i, &p) in power.iter().enumerate() {
            let y = i * HEIGHT / power.len();
            col[y] = col[y].max(p);
        }
        self.frames += 1;
    }

    pub fn render(&self, codec: &str, rate: u32, bits: Option<u32>, duration: f64) -> RgbImage {
        let mut img = RgbImage::from_pixel(2560, 1280, Rgb([12, 15, 21]));
        for x in 0..WIDTH {
            let start = x * self.frames / (WIDTH * self.stride);
            let end = ((x + 1) * self.frames).div_ceil(WIDTH * self.stride);
            for y in 0..HEIGHT {
                let p = self.columns[start..end]
                    .iter()
                    .map(|c| c[y])
                    .fold(0., f32::max);
                img.put_pixel(
                    (LEFT + x) as u32,
                    (TOP + HEIGHT - 1 - y) as u32,
                    rainbow(10. * p.log10()),
                );
            }
        }
        let seconds = duration.round() as usize;
        let ms = (duration * 1000.).round() as usize;
        let depth = bits.map_or("N/A".to_owned(), |n| format!("{n} BIT"));
        let header = format!(
            "{codec}   /   {rate} HZ   /   {depth}   /   {}.{:03}",
            clock(ms / 1000),
            ms % 1000
        );
        text(&mut img, LEFT, 28, &header, 4);
        text(&mut img, 48, 31, "kHz", 3);
        text(&mut img, BAR, 31, "dBFS", 3);
        for y in 0..HEIGHT {
            let c = rainbow(-120. * y as f32 / (HEIGHT - 1) as f32);
            for x in BAR..BAR + 38 {
                img.put_pixel(x as u32, (y + TOP) as u32, c);
            }
        }
        let nyquist = rate as f64 / 2000.;
        let step = [0.5, 1., 2., 4., 8., 16., 32., 64.]
            .into_iter()
            .find(|s| nyquist <= 12. * s)
            .unwrap_or(nyquist / 10.);
        let ticks = (0..)
            .map(|i| i as f64 * step)
            .take_while(|&f| f < nyquist - step * 0.45)
            .chain(std::iter::once(nyquist));
        for khz in ticks {
            let y = TOP + HEIGHT - 1 - ((HEIGHT - 1) as f64 * (khz / nyquist)).round() as usize;
            let label = format!("{khz:.3}");
            let label = label.trim_end_matches('0').trim_end_matches('.');
            let scale = if label.len() > 6 { 2 } else { 3 };
            text(
                &mut img,
                LEFT - 14 - 6 * scale * label.len(),
                y - 10,
                label,
                scale,
            );
            for dx in 1..=10 {
                img.put_pixel((LEFT - dx) as u32, y as u32, INK);
            }
        }
        for i in 0..=12 {
            let y = TOP + i * (HEIGHT - 1) / 12;
            text(
                &mut img,
                BAR + 62,
                y - 10,
                &format!("{} dB", -(i as i32) * 10),
                3,
            );
            for dx in 0..10 {
                img.put_pixel((BAR + 38 + dx) as u32, y as u32, INK);
            }
        }
        let step = [1, 2, 5, 10, 15, 20, 30, 60, 120, 300, 600, 900, 1800, 3600]
            .into_iter()
            .find(|s| seconds <= 12 * s)
            .unwrap_or(seconds.div_ceil(10));
        let ticks = (0..seconds.saturating_sub(step * 2 / 3))
            .step_by(step)
            .chain(std::iter::once(seconds));
        for t in ticks {
            let x = LEFT + t * (WIDTH - 1) / seconds.max(1);
            for dy in 0..12 {
                img.put_pixel(x as u32, (TOP + HEIGHT + dy) as u32, INK);
            }
            let label = clock(t);
            text(&mut img, x - label.len() * 9, TOP + HEIGHT + 28, &label, 3);
        }
        img
    }
}

fn clock(sec: usize) -> String {
    format!("{:02}:{:02}", sec / 60, sec % 60)
}

fn rainbow(db: f32) -> Rgb<u8> {
    const STOPS: [[u8; 3]; 7] = [
        [0, 0, 0],
        [9, 18, 155],
        [0, 219, 255],
        [0, 211, 74],
        [255, 241, 0],
        [255, 28, 0],
        [255, 255, 255],
    ];
    let v = ((db + 120.) / 20.).clamp(0., 6.);
    let i = (v as usize).min(5);
    Rgb(std::array::from_fn(|j| {
        let a = STOPS[i][j] as f32;
        (a + (STOPS[i + 1][j] as f32 - a) * (v - i as f32)).round() as u8
    }))
}

// Five columns per glyph, least-significant bit on top.
fn text(img: &mut RgbImage, x: usize, y: usize, s: &str, scale: usize) {
    for (i, ch) in s.chars().enumerate() {
        let glyph = match ch {
            '0' => [62, 81, 73, 69, 62],
            '1' => [0, 66, 127, 64, 0],
            '2' => [98, 81, 73, 73, 70],
            '3' => [34, 65, 73, 73, 54],
            '4' => [24, 20, 18, 127, 16],
            '5' => [39, 69, 69, 69, 57],
            '6' => [60, 74, 73, 73, 48],
            '7' => [1, 113, 9, 5, 3],
            '8' => [54, 73, 73, 73, 54],
            '9' => [6, 73, 73, 41, 30],
            ':' => [0, 0, 54, 0, 0],
            '.' => [0, 96, 96, 0, 0],
            '-' => [8; 5],
            '/' => [32, 16, 8, 4, 2],
            '_' => [64; 5],
            'k' => [127, 16, 40, 68, 0],
            'z' => [68, 100, 84, 76, 68],
            'd' => [56, 68, 68, 72, 127],
            _ => match ch.to_ascii_uppercase() {
                'A' => [126, 9, 9, 9, 126],
                'B' => [127, 73, 73, 73, 54],
                'C' => [62, 65, 65, 65, 34],
                'D' => [127, 65, 65, 34, 28],
                'E' => [127, 73, 73, 73, 65],
                'F' => [127, 9, 9, 9, 1],
                'G' => [62, 65, 73, 73, 122],
                'H' => [127, 8, 8, 8, 127],
                'I' => [0, 65, 127, 65, 0],
                'J' => [32, 64, 65, 63, 1],
                'K' => [127, 8, 20, 34, 65],
                'L' => [127, 64, 64, 64, 64],
                'M' => [127, 2, 12, 2, 127],
                'N' => [127, 4, 8, 16, 127],
                'O' => [62, 65, 65, 65, 62],
                'P' => [127, 9, 9, 9, 6],
                'Q' => [62, 65, 81, 33, 94],
                'R' => [127, 9, 25, 41, 70],
                'S' => [38, 73, 73, 73, 50],
                'T' => [1, 1, 127, 1, 1],
                'U' => [63, 64, 64, 64, 63],
                'V' => [31, 32, 64, 32, 31],
                'W' => [127, 32, 24, 32, 127],
                'X' => [99, 20, 8, 20, 99],
                'Y' => [3, 4, 120, 4, 3],
                'Z' => [97, 81, 73, 69, 67],
                _ => [0; 5],
            },
        };
        for (col, bits) in glyph.iter().enumerate() {
            for row in 0..7 {
                if bits & (1 << row) == 0 {
                    continue;
                }
                for dx in 0..scale {
                    for dy in 0..scale {
                        img.put_pixel(
                            (x + (6 * i + col) * scale + dx) as u32,
                            (y + row * scale + dy) as u32,
                            INK,
                        );
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_stream_compacts_without_losing_peaks() {
        let mut raster = Raster::new();
        let mut power = [0.; 2];
        for i in 0..=4 * WIDTH {
            power[1] = if i == 3 { 1. } else { 0. };
            raster.push(&power);
        }
        assert_eq!(raster.stride, 4);
        assert_eq!(raster.columns.len(), WIDTH + 1);
        assert_eq!(raster.columns[0][HEIGHT / 2], 1.);
        assert_eq!(raster.columns[1][HEIGHT / 2], 0.);
        assert_eq!(rainbow(-120.), Rgb([0; 3]));
        assert_eq!(rainbow(0.), Rgb([255; 3]));
    }
}
