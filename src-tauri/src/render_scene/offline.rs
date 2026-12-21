use super::{RenderCamera, RenderScene};
use crate::{ipr::Exported, render_bvh::CpuTree, render_reference::sample_offset};
use std::sync::atomic::{AtomicBool, Ordering};

pub const CANCELLED: &str = "Cancelled / 取消済み / 已取消";

impl RenderScene {
    pub(super) fn prepare_cpu_tree(&mut self, cancel: &AtomicBool) -> Result<(), String> {
        if self.info.triangles > 2_000_000 {
            return Err("CPU render limit / CPU描画上限 / CPU 渲染上限: 2,000,000 △".into());
        }
        let mut faces = Vec::with_capacity(self.info.triangles);
        for (index, instance) in self.instances.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                return Err(CANCELLED.into());
            }
            faces.extend(instance.geometry.faces().iter().map(|face| {
                (
                    face.map(|p| crate::renderer::world_point(instance.model, p)),
                    index,
                )
            }));
        }
        self.offline = Some(CpuTree::new(faces));
        Ok(())
    }

    pub fn render_cpu(
        mut self,
        camera: Option<RenderCamera>,
        cancel: &AtomicBool,
    ) -> Result<(Exported, Vec<image::Rgb<f32>>), String> {
        let config = std::sync::Arc::make_mut(&mut self.info.configuration);
        if let Some(camera) = camera {
            config.cameras.insert(0, camera);
            config.settings.camera_id = Some(0);
        }
        let settings = config.settings.clone();
        let width = settings.width as usize;
        let height = settings.height as usize;
        self.prepare_cpu_tree(cancel)?;
        let offsets: Vec<_> = (0..settings.samples).map(sample_offset).collect();
        let mut pixels = vec![image::Rgb([0.; 3]); width * height];
        let workers = std::thread::available_parallelism()
            .map_or(1, usize::from)
            .min(32);
        let rows = height.div_ceil(workers);
        let mut info = Exported {
            width: settings.width,
            height: settings.height,
            samples: settings.samples,
            min_pixel_samples: settings.samples,
            max_pixel_samples: 0,
        };
        let scene = &self;
        let offsets = &offsets;
        std::thread::scope(|scope| -> Result<(), String> {
            let mut jobs = Vec::new();
            for (band, chunk) in pixels.chunks_mut(rows * width).enumerate() {
                jobs.push(scope.spawn(move || -> Result<_, String> {
                    let mut min = settings.samples;
                    let mut max = 0;
                    for (index, pixel) in chunk.iter_mut().enumerate() {
                        let xy = [(index % width) as u32, (band * rows + index / width) as u32];
                        let (rgb, count) =
                            scene.integrate(xy, offsets, settings.adaptive_sampling, cancel)?;
                        *pixel = image::Rgb(rgb);
                        min = min.min(count);
                        max = max.max(count);
                    }
                    Ok((min, max))
                }));
            }
            for job in jobs {
                let (min, max) = job.join().map_err(|_| "CPU render worker failed")??;
                info.min_pixel_samples = info.min_pixel_samples.min(min);
                info.max_pixel_samples = info.max_pixel_samples.max(max);
            }
            Ok(())
        })?;
        Ok((info, pixels))
    }

    fn integrate(
        &self,
        xy: [u32; 2],
        offsets: &[[f32; 18]],
        adaptive: bool,
        cancel: &AtomicBool,
    ) -> Result<([f32; 3], u32), String> {
        let mut mean = [0f64; 3];
        let mut m2 = [0f64; 3];
        let mut stable = false;
        let mut count = 0;
        for offset in offsets {
            if cancel.load(Ordering::Relaxed) {
                return Err(CANCELLED.into());
            }
            let sample = self.reference_sample(xy, *offset)?;
            count += 1;
            let n = f64::from(count);
            for channel in 0..3 {
                let value = f64::from(sample[channel]);
                if !value.is_finite() || value < 0. || value >= 2f64.powi(127) {
                    return Err("Invalid HDR radiance".into());
                }
                let delta = value - mean[channel];
                mean[channel] += delta / n;
                m2[channel] += delta * (value - mean[channel]);
            }
            if adaptive && count >= 16 && count % 8 == 0 {
                let converged =
                    (0..3).all(|c| (m2[c] / (n * (n - 1.))).sqrt() <= 0.002 + 0.04 * mean[c]);
                if stable && converged {
                    break;
                }
                stable = converged;
            }
        }
        Ok((mean.map(|v| v as f32), count))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_frame_matches_brute_force_with_instances() {
        let mut scene = RenderScene::fixed_scene(
            true, true, false, true, false, false, None, None, false, false, false, None,
        )
        .unwrap();
        let settings = &mut std::sync::Arc::make_mut(&mut scene.info.configuration).settings;
        settings.width = 15;
        settings.height = 11;
        settings.samples = 1;
        let expected: Vec<_> = (0..165)
            .map(|index| scene.reference_pixel([index % 15, index / 15]).unwrap())
            .collect();
        let (_, frame) = scene.render_cpu(None, &AtomicBool::new(false)).unwrap();
        assert_eq!(frame.len(), expected.len());
        for (actual, reference) in frame.iter().zip(expected) {
            for (value, target) in actual.0.into_iter().zip(reference) {
                assert!((value - target).abs() <= 1e-5);
            }
        }
    }
}
