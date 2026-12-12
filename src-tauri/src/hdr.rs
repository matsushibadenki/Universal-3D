//! Bounded Radiance RGBE loading. Pixel data stays in Rust/GPU memory.
use image::{codecs::hdr::HdrDecoder, ImageDecoder};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{BufReader, Read},
    path::PathBuf,
    sync::{Arc, Mutex, Weak},
    time::SystemTime,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Environment {
    pub path: PathBuf,
    pub intensity: f32,
    pub rotation_degrees: f32,
    #[serde(default)]
    pub group: u8,
    #[serde(skip)]
    pub image: Option<Arc<HdrImage>>,
}

impl PartialEq for Environment {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path
            && self.intensity == other.intensity
            && self.rotation_degrees == other.rotation_degrees
            && self.group == other.group
            && match (&self.image, &other.image) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            }
    }
}

impl Environment {
    pub fn validate(&self) -> bool {
        !self.path.as_os_str().is_empty()
            && self.path.as_os_str().len() <= 8192
            && (0. ..=100.).contains(&self.intensity)
            && (-360. ..=360.).contains(&self.rotation_degrees)
            && self.group < 4
    }

    pub fn load(&mut self) -> Result<(), String> {
        if !self.validate() {
            return Err("Invalid HDR settings / HDR設定が不正です / HDR 设置无效".into());
        }
        if self.image.is_some() {
            return Ok(());
        }
        let path = self.path.canonicalize().map_err(display)?;
        let file = File::open(&path).map_err(display)?;
        let metadata = file.metadata().map_err(display)?;
        const FILE_LIMIT: u64 = 64 * 1024 * 1024;
        if !metadata.is_file() || metadata.len() > FILE_LIMIT {
            return Err(
                "Invalid HDR file or size / HDRファイルまたは容量が不正です / HDR 文件或大小无效"
                    .into(),
            );
        }
        let modified = metadata.modified().map_err(display)?;
        let mut cache = CACHE.lock().map_err(display)?;
        cache.retain(|entry| entry.image.strong_count() != 0);
        if let Some(image) = cache
            .iter()
            .find(|entry| {
                entry.path == path && entry.length == metadata.len() && entry.modified == modified
            })
            .and_then(|entry| entry.image.upgrade())
        {
            self.image = Some(image);
            return Ok(());
        }
        let resident: usize = cache.iter().map(|entry| entry.bytes).sum();
        let image = Arc::new(HdrImage::decode(
            BufReader::new(file.take(FILE_LIMIT)),
            (64 * 1024 * 1024usize).saturating_sub(resident),
        )?);
        cache.push(Cached {
            path,
            length: metadata.len(),
            modified,
            bytes: image.pixels.len() * 16,
            image: Arc::downgrade(&image),
        });
        self.image = Some(image);
        Ok(())
    }

    pub fn loaded(&self) -> Result<&HdrImage, String> {
        self.image.as_deref().ok_or_else(|| "HDR image unavailable. Select it again / HDR画像を再指定してください / 请重新选择 HDR 图像".into())
    }
}

struct Cached {
    path: PathBuf,
    length: u64,
    modified: SystemTime,
    bytes: usize,
    image: Weak<HdrImage>,
}

static CACHE: Mutex<Vec<Cached>> = Mutex::new(Vec::new());

#[derive(Debug)]
pub struct HdrImage {
    pub width: u32,
    pub height: u32,
    /// RGB radiance and the inclusive, row-major importance CDF in alpha.
    pub pixels: Vec<[f32; 4]>,
}

impl HdrImage {
    pub fn decode(reader: impl Read, available: usize) -> Result<Self, String> {
        let decoder = HdrDecoder::new(reader).map_err(display)?;
        let (source_width, source_height) = decoder.dimensions();
        let count = u64::from(source_width) * u64::from(source_height);
        if !(1..=8_388_608).contains(&count) || source_width > 8192 || source_height > 4096 {
            return Err(
                "HDR dimensions exceed the decode limit / HDR画像が大きすぎます / HDR 图像尺寸超限"
                    .into(),
            );
        }
        let width = source_width.min(1024);
        let height = source_height.min(512);
        if width as usize * height as usize * 16 > available {
            return Err(
                "HDR memory limit exceeded / HDR画像のメモリ上限を超えました / 超出 HDR 内存上限"
                    .into(),
            );
        }
        let mut source = vec![[0f32; 3]; count as usize];
        decoder
            .read_image(bytemuck::cast_slice_mut(&mut source))
            .map_err(display)?;
        if source
            .iter()
            .flatten()
            .any(|value| !(0. ..=1e12).contains(value))
        {
            return Err("Invalid HDR radiance / HDRの輝度値が不正です / HDR 辐射值无效".into());
        }
        let mut pixels = Vec::with_capacity(width as usize * height as usize);
        for y in 0..height {
            for x in 0..width {
                let x0 = x * source_width / width;
                let x1 = (x + 1) * source_width / width;
                let y0 = y * source_height / height;
                let y1 = (y + 1) * source_height / height;
                let mut total = [0f64; 3];
                for sy in y0..y1 {
                    for sx in x0..x1 {
                        let rgb = source[(sy * source_width + sx) as usize];
                        for c in 0..3 {
                            total[c] += f64::from(rgb[c]);
                        }
                    }
                }
                let n = f64::from((x1 - x0) * (y1 - y0));
                pixels.push([
                    (total[0] / n) as f32,
                    (total[1] / n) as f32,
                    (total[2] / n) as f32,
                    0.,
                ]);
            }
        }
        let mut importance = 0.;
        let luminance = |pixel: &[f32; 4]| {
            0.2126 * f64::from(pixel[0])
                + 0.7152 * f64::from(pixel[1])
                + 0.0722 * f64::from(pixel[2])
        };
        let row_measure = |row: u32| {
            let angle = std::f64::consts::PI / f64::from(height);
            (angle * f64::from(row)).cos() - (angle * f64::from(row + 1)).cos()
        };
        for (row, texels) in pixels.chunks_exact(width as usize).enumerate() {
            importance += row_measure(row as u32) * texels.iter().map(luminance).sum::<f64>();
        }
        let mut cumulative = 0.;
        for (row, texels) in pixels.chunks_exact_mut(width as usize).enumerate() {
            let measure = row_measure(row as u32);
            for texel in texels {
                let uniform = measure / (2. * f64::from(width));
                // Keep a uniform component for dark texels next to bilinear highlights.
                cumulative += if importance > 0. {
                    0.99 * measure * luminance(texel) / importance + 0.01 * uniform
                } else {
                    uniform
                };
                texel[3] = cumulative.min(1.) as f32;
            }
        }
        pixels.last_mut().expect("nonempty HDR")[3] = 1.;
        Ok(Self {
            width,
            height,
            pixels,
        })
    }

    pub fn sample(&self, direction: [f32; 3], rotation: f32) -> [f32; 3] {
        let [u, v] = environment_uv(direction, rotation);
        let x = u * self.width as f32 - 0.5;
        let y = v * self.height as f32 - 0.5;
        let (x0, y0) = (x.floor() as i32, y.floor() as i32);
        let (tx, ty) = (x - x.floor(), y - y.floor());
        let texel = |x: i32, y: i32| {
            self.pixels[(y.clamp(0, self.height as i32 - 1) as u32 * self.width
                + x.rem_euclid(self.width as i32) as u32) as usize]
        };
        let [a, b, c, d] = [
            texel(x0, y0),
            texel(x0 + 1, y0),
            texel(x0, y0 + 1),
            texel(x0 + 1, y0 + 1),
        ];
        std::array::from_fn(|i| {
            (a[i] * (1. - tx) + b[i] * tx) * (1. - ty) + (c[i] * (1. - tx) + d[i] * tx) * ty
        })
    }
    pub fn importance_pdf(&self, direction: [f32; 3], rotation: f32) -> f32 {
        let [u, v] = environment_uv(direction, rotation);
        let column = ((u * self.width as f32) as u32).min(self.width - 1);
        let row = ((v * self.height as f32) as u32).min(self.height - 1);
        self.texel_pdf(row * self.width + column)
    }

    pub fn importance_direction(&self, random: [f32; 3], rotation: f32) -> ([f32; 3], f32) {
        let index = self.pixels.partition_point(|pixel| pixel[3] <= random[0]) as u32;
        let row = index / self.width;
        let column = index % self.width;
        let (north, south) = self.row_bounds(row);
        let y = north + (south - north) * random[2];
        let phi = std::f32::consts::TAU
            * ((column as f32 + random[1]) / self.width as f32 - 0.5 - rotation);
        let radius = (1. - y * y).max(0.).sqrt();
        let (sin, cos) = phi.sin_cos();
        ([radius * cos, y, radius * sin], self.texel_pdf(index))
    }

    fn row_bounds(&self, row: u32) -> (f32, f32) {
        let height = self.height as f32;
        let boundary = |row: u32| (std::f32::consts::PI * row as f32 / height).cos();
        (boundary(row), boundary(row + 1))
    }

    fn texel_pdf(&self, index: u32) -> f32 {
        let previous = if index == 0 {
            0.
        } else {
            self.pixels[index as usize - 1][3]
        };
        let mass = self.pixels[index as usize][3] - previous;
        let delta = std::f32::consts::PI / self.height as f32;
        let row = (index / self.width) as f32;
        let area = (std::f32::consts::TAU / self.width as f32)
            * 2.
            * ((row + 0.5) * delta).sin()
            * (0.5 * delta).sin();
        mass / area
    }
}

fn environment_uv(direction: [f32; 3], rotation: f32) -> [f32; 2] {
    let azimuth = if direction[0] == 0. && direction[2] == 0. {
        0.
    } else {
        direction[2].atan2(direction[0])
    };
    [
        (azimuth / std::f32::consts::TAU + 0.5 + rotation).rem_euclid(1.),
        direction[1].clamp(-1., 1.).acos() / std::f32::consts::PI,
    ]
}

fn display(error: impl std::fmt::Display) -> String {
    error.to_string()
}
